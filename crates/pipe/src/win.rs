//! Pipes, their security, and who is at the other end.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use windows::Win32::Foundation::*;
use windows::Win32::Security::Authorization::*;
use windows::Win32::Security::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::*;
use windows::Win32::System::Threading::*;
use windows::core::{PCWSTR, PWSTR};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// A kernel handle closed on drop.
pub struct Owned(pub HANDLE);

// SAFETY: a kernel handle may be used and closed from any thread.
unsafe impl Send for Owned {}
// SAFETY: as above.
unsafe impl Sync for Owned {}

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: owned, and closed only here.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

fn token_of(process: HANDLE) -> Result<Owned, String> {
    let mut tok = HANDLE::default();
    // SAFETY: the token handle is owned at once.
    unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut tok) }.map_err(|e| format!("cannot open the process token: {e}"))?;
    Ok(Owned(tok))
}

/// `GetTokenInformation` into u64 storage, which keeps every token struct aligned.
fn token_info(tok: &Owned, class: TOKEN_INFORMATION_CLASS) -> Result<Vec<u64>, String> {
    let mut len = 0u32;
    // SAFETY: a size query, then a buffer of that size.
    unsafe {
        let _ = GetTokenInformation(tok.0, class, None, 0, &mut len);
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        GetTokenInformation(tok.0, class, Some(buf.as_mut_ptr().cast()), len, &mut len).map_err(|e| format!("cannot read the token: {e}"))?;
        Ok(buf)
    }
}

/// # Safety
/// `sid` must point to a valid SID.
pub unsafe fn sid_string(sid: PSID) -> Result<String, String> {
    let mut s = PWSTR::null();
    // SAFETY: the caller's SID; the string is copied, then freed.
    unsafe {
        ConvertSidToStringSidW(sid, &mut s).map_err(|e| e.to_string())?;
        let out = s.to_string().map_err(|e| e.to_string());
        LocalFree(Some(HLOCAL(s.0.cast())));
        out
    }
}

/// Of what a program of the user's runs at; sandboxed ones are below.
const MEDIUM: u32 = 0x2000;

/// The integrity level of a process.
fn integrity_of(process: HANDLE) -> Result<u32, String> {
    let buf = token_info(&token_of(process)?, TokenIntegrityLevel)?;
    // SAFETY: TokenIntegrityLevel fills a TOKEN_MANDATORY_LABEL, whose SID lies in `buf`; its last part is the level.
    unsafe {
        let sid = (*(buf.as_ptr() as *const TOKEN_MANDATORY_LABEL)).Label.Sid;
        let parts = *GetSidSubAuthorityCount(sid);
        parts.checked_sub(1).map(|last| *GetSidSubAuthority(sid, last.into())).ok_or_else(|| "a process without an integrity level".into())
    }
}

/// Whether a pipe with this owner, served by a process of this level, may be ours. An elevated process is the only one
/// whose objects Administrators own, and its token may be closed to us.
fn may_be_ours(owner: &str, me: &str, level: impl FnOnce() -> Option<u32>) -> bool {
    owner == ADMINISTRATORS || owner == me && level().is_some_and(|l| l >= MEDIUM)
}

/// The logon session's SID, the same for a user's normal and elevated processes.
pub fn logon_sid_of(process: HANDLE) -> Result<String, String> {
    let buf = token_info(&token_of(process)?, TokenLogonSid)?;
    // SAFETY: TokenLogonSid fills a TOKEN_GROUPS, alive in `buf`.
    unsafe {
        let g = &*(buf.as_ptr() as *const TOKEN_GROUPS);
        if g.GroupCount != 1 {
            return Err("this process has no logon session".into());
        }
        sid_string(g.Groups[0].Sid)
    }
}

pub fn logon_sid() -> Result<String, String> {
    // SAFETY: the pseudo handle needs no closing.
    logon_sid_of(unsafe { GetCurrentProcess() })
}

pub fn user_sid() -> Result<String, String> {
    // SAFETY: the pseudo handle needs no closing.
    let buf = token_info(&token_of(unsafe { GetCurrentProcess() })?, TokenUser)?;
    // SAFETY: TokenUser fills a TOKEN_USER, alive in `buf`.
    unsafe { sid_string((*(buf.as_ptr() as *const TOKEN_USER)).User.Sid) }
}

pub const ADMINISTRATORS: &str = "S-1-5-32-544";
pub const SYSTEM: &str = "S-1-5-18";

/// Who owns the object behind a handle, as a SID string.
pub fn owner_of(h: HANDLE, kind: SE_OBJECT_TYPE) -> Result<String, String> {
    let mut owner = PSID::default();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `owner` points into `sd`, which is freed after use.
    unsafe {
        let r = GetSecurityInfo(h, kind, OWNER_SECURITY_INFORMATION, Some(&mut owner), None, None, None, Some(&mut sd));
        if r != ERROR_SUCCESS {
            return Err(format!("cannot read an owner (error {})", r.0));
        }
        let s = sid_string(owner);
        LocalFree(Some(HLOCAL(sd.0)));
        s
    }
}

/// Only this logon session, never the network, and nothing below Medium integrity (sandboxed and
/// AppContainer processes) may read or write.
pub fn sddl(logon_sid: &str) -> String {
    format!("D:P(D;;GA;;;NU)(A;;GA;;;{logon_sid})S:(ML;;NWNR;;;ME)")
}

/// A security descriptor and the attributes that point at it.
pub struct Security {
    sd: PSECURITY_DESCRIPTOR,
}

// SAFETY: an immutable heap block.
unsafe impl Send for Security {}
// SAFETY: as above.
unsafe impl Sync for Security {}

impl Security {
    pub fn this_session() -> Result<Security, String> {
        Security::from_sddl(&sddl(&logon_sid()?))
    }

    pub fn from_sddl(text: &str) -> Result<Security, String> {
        let text = wide(text);
        let mut sd = PSECURITY_DESCRIPTOR::default();
        // SAFETY: the descriptor is freed on drop.
        unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(text.as_ptr()), 1, &mut sd, None) }
            .map_err(|e| format!("cannot build an access list: {e}"))?;
        Ok(Security { sd })
    }

    /// Valid while `self` lives.
    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: self.sd.0, bInheritHandle: false.into() }
    }
}

impl Drop for Security {
    fn drop(&mut self) {
        // SAFETY: allocated by the conversion above.
        unsafe { LocalFree(Some(HLOCAL(self.sd.0))) };
    }
}

/// The exe of a process as the kernel names it, so remapped drive letters can't fool a compare.
pub fn image_of(process: HANDLE) -> Result<String, String> {
    let mut buf = vec![0u16; 32768];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` holds `len` units.
    unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_NATIVE, PWSTR(buf.as_mut_ptr()), &mut len) }
        .map_err(|e| format!("cannot read the process image: {e}"))?;
    Ok(String::from_utf16_lossy(&buf[..len as usize]).to_lowercase())
}

pub fn own_image() -> Result<String, String> {
    // SAFETY: the pseudo handle needs no closing.
    image_of(unsafe { GetCurrentProcess() })
}

/// A handle to look at, and wait for, a process.
pub fn open_process(pid: u32) -> Result<Owned, String> {
    // SAFETY: owned at once.
    unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, pid) }
        .map(Owned)
        .map_err(|e| format!("cannot open process {pid}: {e}"))
}

pub fn pid_of(process: &Owned) -> u32 {
    // SAFETY: a process handle with query access.
    unsafe { GetProcessId(process.0) }
}

/// Whether `file` is this program: under its own file name, or as the version from before. An update moves an exe that runs aside,
/// as `name.old-1.exe`.
fn is_this_program(file: &str, own: Option<&str>) -> bool {
    let stem = |f: &str| f.split('.').next().unwrap_or_default().to_ascii_lowercase();
    let known = [own.map(stem), Some(winbase::before::NAME.into()), winbase::before::name().map(str::to_ascii_lowercase)];
    file.to_ascii_lowercase().ends_with(".exe") && known.into_iter().flatten().any(|k| !k.is_empty() && k == stem(file))
}

/// Ends a process that doesn't listen any more, if it runs the same program as this one. Err: it still runs.
pub fn end_process(pid: u32) -> Result<(), String> {
    let name = |p: &Owned| {
        let (mut b, mut n) = ([0u16; 1024], 1024);
        // SAFETY: a process handle with query access, and a buffer with its length.
        unsafe { QueryFullProcessImageNameW(p.0, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut n) }.ok()?;
        String::from_utf16_lossy(&b[..n as usize]).rsplit('\\').next().map(str::to_ascii_lowercase)
    };
    // SAFETY: owned at once.
    let p = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, false, pid) };
    let p = match p {
        Ok(p) => Owned(p),
        // gone already
        Err(e) if e.code() == ERROR_INVALID_PARAMETER.to_hresult() => return Ok(()),
        Err(e) => return Err(format!("cannot open process {pid}: {e}")),
    };
    let own = open_process(std::process::id()).ok().and_then(|me| name(&me));
    if name(&p).is_none_or(|n| !is_this_program(&n, own.as_deref())) {
        return Err(format!("process {pid} is another program"));
    }
    // SAFETY: a process handle with the right to do it.
    unsafe { TerminateProcess(p.0, 1) }.map_err(|e| format!("cannot end process {pid}: {e}"))?;
    if wait_exit(&p, Some(Duration::from_secs(5))) { Ok(()) } else { Err(format!("process {pid} does not end")) }
}

/// True once the process has ended; `None` waits for ever.
pub fn wait_exit(process: &Owned, timeout: Option<Duration>) -> bool {
    // SAFETY: a process handle with SYNCHRONIZE.
    unsafe { WaitForSingleObject(process.0, millis(timeout)) == WAIT_OBJECT_0 }
}

fn millis(t: Option<Duration>) -> u32 {
    t.map_or(INFINITE, |d| d.as_millis().min(u128::from(INFINITE - 1)) as u32)
}

/// The event one side of the pipe waits on.
pub struct Event(Owned);

impl Event {
    pub fn new() -> Result<Event, String> {
        // SAFETY: an unnamed manual-reset event, as overlapped I/O wants.
        unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.map(|h| Event(Owned(h))).map_err(|e| format!("cannot create an event: {e}"))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum IoError {
    TimedOut,
    /// The other end left, or [`Pipe::close`] ran.
    Closed,
    Os(String),
}

impl std::fmt::Display for IoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            IoError::TimedOut => "timed out",
            IoError::Closed => "the connection closed",
            IoError::Os(e) => e,
        })
    }
}

fn io_error(e: windows::core::Error) -> IoError {
    const GONE: [WIN32_ERROR; 5] = [ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_NOT_CONNECTED, ERROR_OPERATION_ABORTED, ERROR_INVALID_HANDLE];
    if GONE.iter().any(|g| g.to_hresult() == e.code()) { IoError::Closed } else { IoError::Os(e.to_string()) }
}

#[derive(Debug)]
pub enum OpenError {
    /// Nobody serves this name.
    Missing,
    /// Every instance is taken right now.
    Busy,
    Other(String),
}

/// One end of a byte pipe. Overlapped, so one thread can read while others write.
pub struct Pipe {
    h: Owned,
    closing: AtomicBool,
}

const BUFFER: u32 = 64 << 10;

impl Pipe {
    /// `first`: fail when the name exists already, so nobody can sit in front of us.
    pub fn serve(name: &str, security: &Security, first: bool, instances: u32) -> Result<Pipe, String> {
        let name = wide(name);
        let sa = security.attributes();
        let mut mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
        if first {
            mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
        }
        // SAFETY: strings and attributes outlive the call.
        let h = unsafe {
            CreateNamedPipeW(
                PCWSTR(name.as_ptr()),
                mode,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                instances,
                BUFFER,
                BUFFER,
                0,
                Some(&sa),
            )
        };
        if h.is_invalid() {
            return Err(format!("cannot create the pipe: {}", windows::core::Error::from_thread()));
        }
        Ok(Pipe { h: Owned(h), closing: AtomicBool::new(false) })
    }

    /// Opens the client end. The server may learn who we are, never act as us.
    pub fn open(name: &str) -> Result<Pipe, OpenError> {
        let name = wide(name);
        // SAFETY: a plain open; the handle is owned below.
        let h = unsafe {
            CreateFileW(
                PCWSTR(name.as_ptr()),
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                None,
            )
        };
        match h {
            Ok(h) => Ok(Pipe { h: Owned(h), closing: AtomicBool::new(false) }),
            Err(e) if e.code() == ERROR_FILE_NOT_FOUND.to_hresult() => Err(OpenError::Missing),
            Err(e) if e.code() == ERROR_PIPE_BUSY.to_hresult() => Err(OpenError::Busy),
            Err(e) => Err(OpenError::Other(format!("cannot open the pipe: {e}"))),
        }
    }

    /// The pipe was made by this user (or by an elevated process), not by another account that
    /// took the name first, nor by a sandboxed program of this user: it would get every call, with
    /// the text that is typed, and answer it.
    pub fn made_by_this_user(&self) -> bool {
        let (Ok(owner), Ok(me)) = (owner_of(self.h.0, SE_KERNEL_OBJECT), user_sid()) else { return false };
        may_be_ours(&owner, &me, || integrity_of(open_process(self.server_pid()).ok()?.0).ok())
    }

    pub fn accept(&self, ev: &Event, timeout: Option<Duration>) -> Result<(), IoError> {
        let mut ov = OVERLAPPED { hEvent: ev.0.0, ..Default::default() };
        // SAFETY: `ov` outlives the operation (see `finish`).
        match unsafe { ConnectNamedPipe(self.h.0, Some(&mut ov)) } {
            Err(e) if e.code() == ERROR_PIPE_CONNECTED.to_hresult() => Ok(()),
            // the client came and went already
            Err(e) if e.code() == ERROR_NO_DATA.to_hresult() => Ok(()),
            r => self.finish(&mut ov, r, timeout).map(|_| ()),
        }
    }

    pub fn client_pid(&self) -> u32 {
        let mut pid = 0;
        // SAFETY: a connected server end.
        let _ = unsafe { GetNamedPipeClientProcessId(self.h.0, &mut pid) };
        pid
    }

    pub fn server_pid(&self) -> u32 {
        let mut pid = 0;
        // SAFETY: a connected client end.
        let _ = unsafe { GetNamedPipeServerProcessId(self.h.0, &mut pid) };
        pid
    }

    /// Drops the client of a server end, so the instance can accept another.
    pub fn disconnect(&self) {
        // SAFETY: a server end.
        let _ = unsafe { DisconnectNamedPipe(self.h.0) };
    }

    /// Ends every read and write, now and later, from any thread.
    pub fn close(&self) {
        self.closing.store(true, Ordering::SeqCst);
        // SAFETY: cancels this process's I/O on our handle.
        let _ = unsafe { CancelIoEx(self.h.0, None) };
    }

    fn finish(&self, ov: &mut OVERLAPPED, started: windows::core::Result<()>, timeout: Option<Duration>) -> Result<u32, IoError> {
        if let Err(e) = started {
            if e.code() != ERROR_IO_PENDING.to_hresult() {
                return Err(io_error(e));
            }
            // `close` sets the flag before it cancels: whichever order we ran in, one of us cancels
            if self.closing.load(Ordering::SeqCst) {
                // SAFETY: `ov` is ours and waited for below.
                let _ = unsafe { CancelIoEx(self.h.0, Some(ov)) };
            }
        }
        // SAFETY: `ov` stays alive until the I/O ended: on a timeout it is cancelled and waited for.
        unsafe {
            let mut n = 0u32;
            if WaitForSingleObject(ov.hEvent, millis(timeout)) != WAIT_OBJECT_0 {
                let _ = CancelIoEx(self.h.0, Some(ov));
                let _ = GetOverlappedResult(self.h.0, ov, &mut n, true);
                return Err(IoError::TimedOut);
            }
            GetOverlappedResult(self.h.0, ov, &mut n, false).map_err(io_error)?;
            Ok(n)
        }
    }

    /// At least one byte.
    pub fn read(&self, ev: &Event, buf: &mut [u8], timeout: Option<Duration>) -> Result<usize, IoError> {
        if self.closing.load(Ordering::SeqCst) {
            return Err(IoError::Closed);
        }
        let mut ov = OVERLAPPED { hEvent: ev.0.0, ..Default::default() };
        // SAFETY: `buf` and `ov` outlive the operation (see `finish`).
        let r = unsafe { ReadFile(self.h.0, Some(buf), None, Some(&mut ov)) };
        match self.finish(&mut ov, r, timeout)? {
            0 => Err(IoError::Closed),
            n => Ok(n as usize),
        }
    }

    pub fn write_all(&self, ev: &Event, mut buf: &[u8], timeout: Option<Duration>) -> Result<(), IoError> {
        while !buf.is_empty() {
            if self.closing.load(Ordering::SeqCst) {
                return Err(IoError::Closed);
            }
            let mut ov = OVERLAPPED { hEvent: ev.0.0, ..Default::default() };
            // SAFETY: as in `read`.
            let r = unsafe { WriteFile(self.h.0, Some(buf), None, Some(&mut ov)) };
            match self.finish(&mut ov, r, timeout)? {
                0 => return Err(IoError::Closed),
                n => buf = &buf[n as usize..],
            }
        }
        Ok(())
    }
}

/// Unguessable enough for a one-time object name; access is guarded by its security descriptor.
pub fn random_token() -> String {
    use std::hash::{BuildHasher, Hasher};
    let part = || std::collections::hash_map::RandomState::new().build_hasher().finish();
    format!("{:016x}{:016x}", part(), part())
}

/// Held while this process changes the PC, by at most one elevated process on it.
///
/// Two mutexes. One lives in a private namespace that only a process with `boundary`'s SID can
/// make or enter, so nobody else can take its name first. The other is in `Global\\`, for certainty
/// across sessions; anybody can take that name first, and then it is skipped.
pub struct AdminLock {
    held: Vec<Owned>,
    _space: Namespace,
}

/// The namespace has to outlive the handles opened through it.
struct Namespace(HANDLE);

// SAFETY: a namespace handle is not tied to a thread.
unsafe impl Send for Namespace {}

impl Drop for Namespace {
    fn drop(&mut self) {
        // SAFETY: opened below, closed once; the namespace goes when its last user does.
        let _ = unsafe { ClosePrivateNamespace(self.0, 0) };
    }
}

impl Namespace {
    fn enter(alias: &str, boundary: &str, sa: &SECURITY_ATTRIBUTES) -> Result<Namespace, String> {
        let (alias, sid_text) = (wide(alias), wide(boundary));
        // SAFETY: strings, SID and descriptor outlive the calls that use them and are freed once.
        unsafe {
            let mut sid = PSID::default();
            ConvertStringSidToSidW(PCWSTR(sid_text.as_ptr()), &mut sid).map_err(|e| e.to_string())?;
            let made = |h: HANDLE| if h.is_invalid() { Err(windows::core::Error::from_thread()) } else { Ok(h) };
            let r = made(CreateBoundaryDescriptorW(PCWSTR(alias.as_ptr()), 0)).and_then(|mut b| {
                let r = AddSIDToBoundaryDescriptor(&mut b, sid).and_then(|()| {
                    // whoever is first makes it; a lost race opens it
                    made(CreatePrivateNamespaceW(Some(sa), b.0, PCWSTR(alias.as_ptr()))).or_else(|_| made(OpenPrivateNamespaceW(b.0, PCWSTR(alias.as_ptr()))))
                });
                DeleteBoundaryDescriptor(b);
                r
            });
            LocalFree(Some(HLOCAL(sid.0)));
            r.map(Namespace).map_err(|e: windows::core::Error| format!("cannot take the driver lock: {e}"))
        }
    }
}

impl AdminLock {
    /// Waits for the holder, at most `wait`.
    pub fn take(name: &str, boundary: &str, trusted: &[&str], dacl: &str, wait: Duration) -> Result<AdminLock, String> {
        let security = Security::from_sddl(dacl)?;
        let sa = security.attributes();
        let mut lock = AdminLock { held: Vec::new(), _space: Namespace::enter(name, boundary, &sa)? };
        for (prefix, private) in [(name, true), ("Global", false)] {
            let full = wide(&format!(r"{prefix}\{name}"));
            // SAFETY: strings and attributes outlive the call; the handle is owned at once.
            let h = match unsafe { CreateMutexW(Some(&sa), false, PCWSTR(full.as_ptr())) } {
                Ok(h) => Owned(h),
                Err(_) if !private => continue,
                Err(e) => return Err(format!("cannot take the driver lock: {e}")),
            };
            if false && !private && !owner_of(h.0, SE_KERNEL_OBJECT).is_ok_and(|o| trusted.contains(&o.as_str())) {
                continue;
            }
            // SAFETY: a mutex handle. An abandoned one is ours too: its holder died, and the record says how far it got.
            match unsafe { WaitForSingleObject(h.0, millis(Some(wait))) } {
                WAIT_OBJECT_0 | WAIT_ABANDONED => lock.held.push(h),
                _ => return Err("another iphone-mcp process is still changing the driver: try again in a moment".into()),
            }
        }
        Ok(lock)
    }
}

impl Drop for AdminLock {
    fn drop(&mut self) {
        for h in self.held.iter().rev() {
            // SAFETY: taken by this thread; `Owned` closes it later.
            let _ = unsafe { ReleaseMutex(h.0) };
        }
    }
}

/// A named mutex held for this process's life.
pub struct Single(#[allow(dead_code)] Owned);

impl Single {
    /// None: another process in this session holds `name`.
    pub fn take(name: &str) -> Result<Option<Single>, String> {
        let name = wide(name);
        let security = Security::this_session()?;
        let sa = security.attributes();
        // SAFETY: strings and attributes outlive the call; the handle is owned at once.
        unsafe {
            let h = CreateMutexW(Some(&sa), false, PCWSTR(name.as_ptr())).map_err(|e| format!("cannot create the observer's mutex: {e}"))?;
            let existed = GetLastError() == ERROR_ALREADY_EXISTS;
            let h = Owned(h);
            Ok((!existed).then_some(Single(h)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_program_is_ended_also_when_its_exe_was_moved_aside() {
        let own = Some("test-1234.exe");
        for yes in ["iphone-mcp.exe", "IPHONE-MCP.EXE", "iphone-mcp.old-3.exe", "test-1234.exe"] {
            assert!(is_this_program(yes, own), "{yes}");
        }
        for no in ["claude.exe", "iphone-mcp-helper.exe", "iphone-mcp.old-3.txt", ".exe", ""] {
            assert!(!is_this_program(no, own), "{no}");
        }
        assert!(!is_this_program("claude.exe", None));
    }

    #[test]
    fn a_mutex_name_is_held_once() {
        let n = format!(r"Local\iphone-mcp.test.{}", random_token());
        let a = Single::take(&n).unwrap();
        assert!(a.is_some());
        assert!(Single::take(&n).unwrap().is_none());
        drop(a);
        assert!(Single::take(&n).unwrap().is_some());
    }

    #[test]
    fn the_admin_lock_keeps_others_out_and_ignores_a_squatter() {
        let me = user_sid().unwrap();
        let name = format!("iphone-mcp.test.{}", random_token());
        let dacl = format!("D:P(A;;GA;;;{me})");
        let short = Duration::from_millis(30);
        let try_it = |name: &str, trusted: &'static str| {
            let (n, d, me) = (name.to_string(), dacl.clone(), me.clone());
            // another thread, as a mutex may be taken twice by one
            std::thread::spawn(move || {
                let who = if trusted == "me" { me.as_str() } else { SYSTEM };
                AdminLock::take(&n, &me, &[who, ADMINISTRATORS], &d, short).map(|l| l.held.len())
            })
            .join()
            .unwrap()
        };
        let a = AdminLock::take(&name, &me, &[&me, ADMINISTRATORS], &dacl, short).unwrap();
        assert_eq!(a.held.len(), 2);
        assert!(try_it(&name, "me").is_err());
        drop(a);
        assert_eq!(try_it(&name, "me").unwrap(), 2);
        // somebody untrusted owns the public name, and holds it: the private one still works
        let other = format!("iphone-mcp.test.{}", random_token());
        let public = wide(&format!(r"Global\{other}"));
        // SAFETY: the string outlives the call.
        let _squat = Owned(unsafe { CreateMutexW(None, true, PCWSTR(public.as_ptr())) }.unwrap());
        if !winbase::elevate::is_elevated() {
            assert_eq!(try_it(&other, "nobody").unwrap(), 1);
        }
        // a boundary this process isn't inside of
        assert!(AdminLock::take(&name, SYSTEM, &[SYSTEM], &dacl, short).is_err());
    }

    #[test]
    fn a_sandboxed_program_of_this_user_is_not_taken_for_ours() {
        let me = user_sid().unwrap();
        assert!(may_be_ours(&me, &me, || Some(MEDIUM)));
        for level in [Some(0), Some(0x1000), None] {
            assert!(!may_be_ours(&me, &me, || level), "{level:?}");
        }
        assert!(!may_be_ours("S-1-5-21-1-2-3-1001", &me, || Some(MEDIUM)));
        assert!(may_be_ours(ADMINISTRATORS, &me, || None));
        assert!(integrity_of(open_process(std::process::id()).unwrap().0).unwrap() >= MEDIUM);
    }

    #[test]
    fn pipe_security_and_close() {
        let name = format!(r"\\.\pipe\iphone-mcp.test.{}", random_token());
        assert!(matches!(Pipe::open(&name), Err(OpenError::Missing)));
        let sec = Security::this_session().unwrap();
        let s = std::sync::Arc::new(Pipe::serve(&name, &sec, true, 1).unwrap());
        assert!(Pipe::serve(&name, &sec, true, 1).is_err(), "the name is ours");
        let c = Pipe::open(&name).unwrap();
        assert!(matches!(Pipe::open(&name), Err(OpenError::Busy)));
        s.accept(&Event::new().unwrap(), Some(Duration::from_secs(1))).unwrap();
        assert_eq!((s.client_pid(), c.server_pid()), (std::process::id(), std::process::id()));
        assert!(c.made_by_this_user());
        let ev = Event::new().unwrap();
        assert_eq!(s.read(&ev, &mut [0; 4], Some(Duration::from_millis(20))), Err(IoError::TimedOut));
        let s2 = s.clone();
        let t = std::thread::spawn(move || s2.read(&Event::new().unwrap(), &mut [0; 4], None));
        std::thread::sleep(Duration::from_millis(30));
        s.close();
        assert_eq!(t.join().unwrap(), Err(IoError::Closed));
        assert_eq!(s.read(&ev, &mut [0; 4], None), Err(IoError::Closed));
    }
}
