//! Where a tool may write on this PC, and what it may read to send away. Paths come from an agent, and what the agent says can
//! come from a web page or a message. Ordinary folders need no question; refused are places from which programs start by
//! themselves, those of Windows and of installed programs, our own, and on the way out what holds secrets.
//!
//! A path is judged twice: before anything is done, with every link followed by hand, and again by the file that was really
//! opened, as a link can be put there in between. The folder is held open meanwhile, so that nobody can swap it.

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Seek};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetFinalPathNameByHandleW, FileDispositionInfo, GetFileInformationByHandle, MoveFileExW, SetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, GETFINALPATHNAMEBYHANDLE_FLAGS};
use windows::Win32::UI::Shell::*;
use windows::core::HSTRING;

use crate::setup::sys;

#[derive(Debug)]
pub enum Fail {
    /// Not a full path of a file.
    Bad(&'static str),
    /// One sentence that says why, and what to take instead.
    Refused(String),
    Io(std::io::Error),
}

type Res<T> = Result<T, Fail>;

#[derive(Clone, Copy, PartialEq)]
enum To {
    Write,
    Send,
}

const LINKS: usize = 32;
/// GetDriveTypeW's answer for a network drive.
const REMOTE: u32 = 4;
/// Folders whose files tell a program what to run, wherever they are.
const RUNS: [&str; 14] = [".git", ".claude", ".vscode", ".husky", ".ssh", ".cursor", ".codex", ".gemini", ".windsurf", ".continue", ".zed", ".idea", ".devcontainer", ".agents"];
/// The same for single files: what a coding agent or a shell takes as its orders.
const RUN_FILES: [&str; 11] = [".mcp.json", "mcp.json", "claude.md", "claude.local.md", "agents.md", "gemini.md", ".cursorrules", ".windsurfrules", ".clinerules", ".envrc", "desktop.ini"];
/// A program loads these by itself when they lie beside it, as an installer in Downloads does.
const LOADED: [&str; 7] = [".dll", ".ocx", ".cpl", ".drv", ".exe.local", ".exe.manifest", ".exe.config"];
/// Folders with keys and passwords, wherever they are.
const KEYS: [&str; 7] = [".ssh", ".gnupg", ".aws", ".azure", ".kube", ".docker", ".claude"];
const KEY_FILES: [&str; 14] = ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519", "id_ed25519_sk", "id_ecdsa_sk", ".netrc", "_netrc", ".git-credentials", ".npmrc", ".pypirc", ".pgpass", ".env", "logins.json"];
const KEY_KINDS: [&str; 10] = ["pem", "ppk", "pfx", "p12", "p8", "kdb", "kdbx", "keystore", "jks", "ovpn"];

fn refuse<T>(why: &str, to: To) -> Res<T> {
    Err(Fail::Refused(match to {
        To::Write => format!("{why}, so nothing was written. Take a folder such as Downloads, Documents or Desktop"),
        To::Send => format!("{why}, so it was not opened. Only the user should copy such a file, by hand"),
    }))
}

/// Before anything is asked of the phone. The place needn't exist yet. Gives it without links in it.
pub fn may_write(p: &Path) -> Res<PathBuf> {
    may(p, To::Write)
}

/// A file of this PC that is to go to the phone.
pub fn may_send(p: &Path) -> Res<PathBuf> {
    may(p, To::Send)
}

fn may(p: &Path, to: To) -> Res<PathBuf> {
    let real = resolved(p, to)?;
    judge(&real, to)?;
    if to == To::Send && is_key(&real) && !File::open(&real).is_ok_and(|f| is_presentation(&f)) {
        return refuse(KEYS_IN_IT, to);
    }
    Ok(real)
}

const KEYS_IN_IT: &str = "That looks like a file with keys or passwords";

fn is_key(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("key"))
}

/// A Keynote presentation has the same ending as a private key, and is a ZIP file. Leaves the file at its start.
fn is_presentation(mut f: &File) -> bool {
    let mut b = [0; 4];
    let zip = f.read_exact(&mut b).is_ok() && b == *b"PK\x03\x04";
    f.rewind().is_ok() && zip
}

/// A folder that is held open: as long as it is, neither it nor one above it can be renamed, deleted or made a link.
pub struct Pinned {
    _dir: File,
    /// The file that is meant, by the folder's real name.
    pub file: PathBuf,
}

/// The folder of a file that is to be made.
pub fn pin(p: &Path) -> Res<Pinned> {
    let real = may_write(p)?;
    let (Some(dir), Some(name)) = (real.parent(), real.file_name()) else { return Err(Fail::Bad("Give the full path of a file on this PC.")) };
    let open = |share: u32| OpenOptions::new().access_mode(FILE_LIST_DIRECTORY.0).share_mode(share).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(dir);
    let held = FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0;
    // somebody else has it open for renaming: then the look at the finished file has to do
    let handle = open(held).or_else(|_| open(held | FILE_SHARE_DELETE.0)).map_err(Fail::Io)?;
    let file = named(&handle).map_err(Fail::Io)?.join(name);
    judge(&file, To::Write)?;
    // where an unquoted path of Windows looks for programs first. A folder may be there
    let root = file.parent().is_some_and(|d| d.parent().is_none());
    if root && (drive_of(&file) == drive_of(&sys::system_root()) || name.eq_ignore_ascii_case("autorun.inf")) {
        return refuse("That is the root of a drive", To::Write);
    }
    Ok(Pinned { _dir: handle, file })
}

fn drive_of(p: &Path) -> Option<char> {
    p.to_str()?.chars().next().map(|c| c.to_ascii_uppercase())
}

/// Makes a new file, and never replaces one.
pub fn create_new(p: &Path) -> Res<(File, Pinned)> {
    let pinned = pin(p)?;
    let f = File::create_new(&pinned.file).map_err(Fail::Io)?;
    check_new(&f, &pinned.file)?;
    Ok((f, pinned))
}

/// A new file that takes long to write. Until it is complete it has another name, and Windows deletes it by itself if this
/// program dies meanwhile. Dropped without [`Part::keep`] nothing is left of it. What exists is never replaced.
/// Only when the PC itself goes down it stays, and then [`clear_left`] finds it by its note.
pub struct Part {
    pub f: File,
    part: PathBuf,
    to: PathBuf,
    /// Windows deletes it when its last handle closes.
    marked: bool,
    kept: bool,
    /// Says where it is. Nobody else can open the note as long as we live, and it goes the same way as the file.
    _note: Option<File>,
    /// Keeps its folder what it is until the file has its name.
    _folder: Pinned,
}

impl Part {
    /// `notes`: the folder of the notes, one for each file that is being written.
    pub fn create(to: &Path, notes: Option<&Path>) -> Res<Part> {
        let mut folder = pin(to)?;
        let to = folder.file.clone();
        // also a link that leads nowhere
        if std::fs::symlink_metadata(&to).is_ok() {
            return Err(Fail::Io(ErrorKind::AlreadyExists.into()));
        }
        // DELETE, to mark it through this handle
        let access = FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0 | DELETE.0;
        // no number twice: Windows refuses a name whose file is about to be deleted
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let mut tries = 0;
        loop {
            let tag = format!("{}-{}", std::process::id(), NEXT.fetch_add(1, Relaxed));
            let part = with_ending(&to, &format!(".{tag}.part"));
            let f = match OpenOptions::new().write(true).create_new(true).access_mode(access).open(&part) {
                Ok(f) => f,
                // left by an older process with our number
                Err(e) if e.kind() == ErrorKind::AlreadyExists && tries < 100 => {
                    tries += 1;
                    continue;
                }
                Err(e) => return Err(Fail::Io(e)),
            };
            check_new(&f, &part)?;
            // some disks can't, and there the part file may stay after a crash
            let marked = delete_on_close(&f, true).is_ok();
            let mut p = Part { f, part, to: to.clone(), marked, kept: false, _note: None, _folder: folder };
            match notes.map(|d| note(d, &tag, &p)) {
                None => {}
                Some(Ok(f)) => p._note = Some(f),
                // the same, for a file in another folder
                Some(Err(e)) if e.kind() == ErrorKind::AlreadyExists && tries < 100 => {
                    tries += 1;
                    folder = p.give_back()?;
                    continue;
                }
                // it does without, and then such a file may stay
                Some(Err(_)) => {}
            }
            return Ok(p);
        }
    }

    /// Another name is needed.
    fn give_back(self) -> Res<Pinned> {
        let to = self.to.clone();
        drop(self);
        pin(&to)
    }

    /// Under its real name from now on. If somebody took that name meanwhile it gets a number, and the answer says which.
    pub fn keep(mut self) -> std::io::Result<PathBuf> {
        if self.marked {
            delete_on_close(&self.f, false)?;
        }
        let stem = self.to.file_stem().unwrap_or_default().to_owned();
        for n in 1..100 {
            let mut to = self.to.clone();
            if n > 1 {
                let mut name = stem.clone();
                name.push(format!("-{n}"));
                if let Some(e) = self.to.extension() {
                    name.push(".");
                    name.push(e);
                }
                to.set_file_name(name);
            }
            // SAFETY: two strings that outlive the call
            match unsafe { MoveFileExW(&verbatim(&self.part), &verbatim(&to), Default::default()) }.map_err(plain_error) {
                Ok(()) => {
                    self.kept = true;
                    return Ok(to);
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Err(ErrorKind::AlreadyExists.into())
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        if !self.kept {
            // one that is marked goes with its last handle anyway
            let _ = std::fs::remove_file(&self.part);
        }
    }
}

fn note(dir: &Path, tag: &str, p: &Part) -> std::io::Result<File> {
    use std::io::Write;
    let path = p.part.to_str().ok_or(ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(dir)?;
    let access = FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0 | DELETE.0;
    let mut f = OpenOptions::new().write(true).create_new(true).access_mode(access).share_mode(0).open(dir.join(format!("{tag}.note")))?;
    // before it is written: a crash takes it along at any moment
    delete_on_close(&f, true)?;
    let (disk, index) = id(&p.f)?;
    write!(f, "{disk:08x} {index:016x}\n{path}")?;
    f.sync_all()?;
    Ok(f)
}

/// Deletes what we were writing when the PC went down: only files that a note names, whose program is gone, which have the
/// name that we give, and which are the very files that we made. Gives those it deleted.
pub fn clear_left(notes: &Path) -> Vec<PathBuf> {
    let Ok(all) = std::fs::read_dir(notes) else { return Vec::new() };
    let mut gone = Vec::new();
    for e in all.flatten() {
        let name = e.file_name();
        let Some(tag) = name.to_str().and_then(|n| n.strip_suffix(".note")).filter(|t| is_tag(t)) else { continue };
        let open = OpenOptions::new().access_mode(FILE_GENERIC_READ.0 | DELETE.0).share_mode(0).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0).open(e.path());
        // it is still being written
        let Ok(mut f) = open else { continue };
        if let Some((of, path)) = read_note(&mut f, tag) {
            match delete_left(of, &path) {
                Some(true) => gone.push(path),
                Some(false) => {}
                // the next start tries again
                None => continue,
            }
        }
        let _ = delete_on_close(&f, true);
    }
    gone
}

/// Our process and a number.
fn is_tag(t: &str) -> bool {
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    t.split_once('-').is_some_and(|(a, b)| number(a) && number(b))
}

fn read_note(f: &mut File, tag: &str) -> Option<((u32, u64), PathBuf)> {
    use std::io::Read;
    let mut s = String::new();
    f.take(1 << 17).read_to_string(&mut s).ok()?;
    let (of, path) = s.split_once('\n')?;
    let (disk, index) = of.split_once(' ')?;
    let of = (u32::from_str_radix(disk, 16).ok()?, u64::from_str_radix(index, 16).ok()?);
    path.ends_with(&format!(".{tag}.part")).then(|| (of, path.into()))
}

/// Whether it was there, was ours, and is deleted. None: it can't be told now.
fn delete_left(of: (u32, u64), path: &Path) -> Option<bool> {
    if may_write(path).is_err() {
        return Some(false);
    }
    let share = FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0;
    let f = match OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES.0 | DELETE.0).share_mode(share).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0).open(path) {
        Ok(f) => f,
        // a disk that isn't plugged in may come back
        Err(e) if e.kind() == ErrorKind::NotFound && path.ancestors().last().is_some_and(Path::exists) => return Some(false),
        Err(_) => return None,
    };
    if !f.metadata().ok()?.is_file() || id(&f).ok()? != of {
        return Some(false);
    }
    delete_on_close(&f, true).ok().map(|()| true)
}

/// The disk, and which file on it, whatever its name.
fn id(f: &File) -> std::io::Result<(u32, u64)> {
    let mut i = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is open, and `i` is ours to write to
    unsafe { GetFileInformationByHandle(HANDLE(f.as_raw_handle()), &mut i) }.map_err(plain_error)?;
    Ok((i.dwVolumeSerialNumber, (i.nFileIndexHigh as u64) << 32 | i.nFileIndexLow as u64))
}

fn with_ending(p: &Path, end: &str) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(end);
    s.into()
}

/// As Windows takes it past 260 characters.
fn verbatim(p: &Path) -> HSTRING {
    match p.to_str() {
        Some(s) if !s.starts_with("\\\\") => HSTRING::from(format!("\\\\?\\{s}")),
        _ => HSTRING::from(p),
    }
}

/// Windows' own number for it, without its HRESULT.
fn plain_error(e: windows::core::Error) -> std::io::Error {
    std::io::Error::from_raw_os_error(e.code().0 & 0xffff)
}

fn delete_on_close(f: &File, on: bool) -> std::io::Result<()> {
    let info = FILE_DISPOSITION_INFO { DeleteFile: on };
    // SAFETY: the handle is open, and `info` is what this class takes, of the size given
    unsafe { SetFileInformationByHandle(HANDLE(f.as_raw_handle()), FileDispositionInfo, std::ptr::from_ref(&info).cast(), size_of_val(&info) as u32) }.map_err(plain_error)
}

/// Whether a file that was just made is where it may be. If not it is deleted.
pub fn check_new(f: &File, at: &Path) -> Res<()> {
    let r = named(f).map_err(Fail::Io).and_then(|p| judge(&p, To::Write));
    if r.is_err() {
        let _ = std::fs::remove_file(at);
    }
    r
}

/// Opens a file of this PC to send it. What is read is the very file that was judged.
pub fn open_to_send(p: &Path) -> Res<File> {
    let real = may_send(p)?;
    let f = File::open(&real).map_err(Fail::Io)?;
    let at = named(&f).map_err(Fail::Io)?;
    judge(&at, To::Send)?;
    // of the very file that is read
    if is_key(&at) && !is_presentation(&f) {
        return refuse(KEYS_IN_IT, To::Send);
    }
    Ok(f)
}

/// The drive and the names under it. No network, no devices, no streams, no way up.
fn plain(p: &Path, to: To) -> Res<(char, Vec<String>)> {
    const FULL: Fail = Fail::Bad("Give the full path of the file on this PC, such as C:\\Users\\Me\\Downloads\\a.txt.");
    let s = p.to_str().ok_or(FULL)?.replace('/', "\\");
    if s.starts_with("\\\\") {
        return refuse("That is a network share or a device", to);
    }
    let mut c = s.chars();
    let (Some(drive), Some(':'), Some('\\')) = (c.next().filter(char::is_ascii_alphabetic), c.next(), c.next()) else { return Err(FULL) };
    if drive_type(drive) == REMOTE {
        return refuse("That is a network drive", to);
    }
    let names: Vec<String> = c.as_str().split('\\').filter(|n| !n.is_empty() && *n != ".").map(str::to_owned).collect();
    for n in &names {
        if n == ".." {
            return refuse("The path has `..` in it", to);
        }
        if n.contains(|c: char| c.is_control() || "<>:\"|?*".contains(c)) {
            return refuse("A name in the path has a character that Windows keeps for itself, such as the colon of a hidden stream", to);
        }
        // Windows drops them, and the name is another one than it seems
        if n.ends_with([' ', '.']) {
            return refuse("A name in the path ends in a dot or a space", to);
        }
        if is_device(n) {
            return refuse("A name in the path is that of a device", to);
        }
    }
    Ok((drive.to_ascii_uppercase(), names))
}

fn is_device(n: &str) -> bool {
    let stem = n.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let port = |p: &str| stem.strip_prefix(p).is_some_and(|n| n.chars().count() == 1 && "0123456789\u{b9}\u{b2}\u{b3}".contains(n));
    matches!(&*stem, "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$") || port("COM") || port("LPT")
}

fn drive_type(drive: char) -> u32 {
    // SAFETY: the string outlives the call.
    unsafe { GetDriveTypeW(&HSTRING::from(format!("{drive}:\\"))) }
}

/// The place with every link followed, none of them by Windows: one that leads to a network share is never opened.
fn resolved(p: &Path, to: To) -> Res<PathBuf> {
    let (drive, names) = plain(p, to)?;
    let root = |d: char| PathBuf::from(format!("{d}:\\"));
    let mut left: Vec<String> = names.into_iter().rev().collect();
    let (mut at, mut links) = (root(drive), 0);
    while let Some(n) = left.pop() {
        if n == ".." {
            // only out of a link
            at.pop();
            continue;
        }
        let next = at.join(&n);
        if !std::fs::symlink_metadata(&next).is_ok_and(|m| m.file_type().is_symlink()) {
            at = next;
            continue;
        }
        links += 1;
        let Some(target) = std::fs::read_link(&next).ok().filter(|_| links <= LINKS) else { return refuse("A link in the path can't be followed", to) };
        let t = target.to_string_lossy().replace('/', "\\");
        let t = t.strip_prefix("\\\\?\\").filter(|r| r.as_bytes().get(1) == Some(&b':')).unwrap_or(&t).to_owned();
        if t.starts_with('\\') && !t.starts_with("\\\\") {
            // from the root of the same drive
            at = at.ancestors().last().unwrap_or(&at).to_owned();
            left.extend(t.split('\\').filter(|n| !n.is_empty()).rev().map(str::to_owned));
        } else if t.starts_with("\\\\") || t.as_bytes().get(1) == Some(&b':') {
            let (d, names) = plain(Path::new(&t), to)?;
            at = root(d);
            left.extend(names.into_iter().rev());
        } else {
            left.extend(t.split('\\').filter(|n| !n.is_empty() && *n != ".").rev().map(str::to_owned));
        }
    }
    Ok(long(&at))
}

/// By its long names, as far as it exists.
fn long(p: &Path) -> PathBuf {
    let mut rest = Vec::new();
    for a in p.ancestors() {
        let open = OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES.0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(a);
        if let Some(real) = open.ok().and_then(|f| named(&f).ok()) {
            return rest.iter().rev().fold(real, |r, n| r.join(n));
        }
        rest.extend(a.file_name());
    }
    p.to_owned()
}

/// Where an open file or folder really is.
fn named(f: &File) -> std::io::Result<PathBuf> {
    let mut b = vec![0u16; 1024];
    loop {
        // SAFETY: the handle is open, and at most b.len() units are written.
        let n = unsafe { GetFinalPathNameByHandleW(HANDLE(f.as_raw_handle()), &mut b, GETFINALPATHNAMEBYHANDLE_FLAGS(0)) } as usize;
        if n == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if n < b.len() {
            let s = String::from_utf16(&b[..n]).map_err(|_| ErrorKind::InvalidData)?;
            // a share stays `\\?\UNC\...`, which `judge` refuses
            return Ok(PathBuf::from(s.strip_prefix("\\\\?\\").filter(|r| r.as_bytes().get(1) == Some(&b':')).unwrap_or(&s)));
        }
        b.resize(n + 1, 0);
    }
}

/// `p` is `dir` or lies in it. Windows takes no notice of capitals.
fn under(p: &Path, dir: &Path) -> bool {
    let low = |p: &Path| p.to_string_lossy().to_lowercase().trim_end_matches('\\').to_owned();
    let (p, d) = (low(p), low(dir));
    !d.is_empty() && (p == d || p.strip_prefix(&d).is_some_and(|r| r.starts_with('\\')))
}

fn known(id: &windows::core::GUID) -> Option<PathBuf> {
    // also one that isn't there yet
    sys::folder(id, KNOWN_FOLDER_FLAG(KF_FLAG_NO_PACKAGE_REDIRECTION.0 | KF_FLAG_DONT_VERIFY.0)).map(|p| long(&p))
}

/// The last word on a real path.
fn judge(p: &Path, to: To) -> Res<()> {
    let s = p.to_string_lossy();
    if s.starts_with("\\\\") {
        return refuse("That leads to a network share or a device", to);
    }
    let names: Vec<String> = p.iter().skip(2).map(|n| n.to_string_lossy().to_lowercase()).collect();
    let last = names.last().map(String::as_str).unwrap_or("");
    let has = |v: &[&str]| names.iter().any(|n| v.contains(&&**n));

    // our own, wherever it is
    let data = |d: PathBuf| {
        let (ours, before) = crate::before::folders(&d);
        under(p, &long(&ours)) || before.is_some_and(|b| under(p, &long(&b)))
    };
    if sys::local_app_data().is_some_and(data) || under(p, &long(&sys::program_data().join("iphone-mcp"))) {
        return refuse("That is where iphone-mcp keeps its own data", to);
    }
    let profile = known(&FOLDERID_Profile);
    let exe = std::env::current_exe().map(|e| long(&e)).unwrap_or_default();
    if let Some(home) = exe.parent().filter(|h| !h.as_os_str().is_empty()) {
        // somebody may run it out of Downloads
        let shared = home.parent().is_none() || profile.as_deref() == Some(home) || [FOLDERID_Downloads, FOLDERID_Desktop, FOLDERID_Documents].iter().filter_map(known).any(|d| d == home);
        let runs = [".exe", ".dll"].iter().any(|e| last.ends_with(e));
        if if shared { runs && p.parent() == Some(home) } else { under(p, home) } {
            return refuse("That is the folder of iphone-mcp itself", to);
        }
    }

    let starts = [FOLDERID_Startup, FOLDERID_CommonStartup];
    if starts.iter().filter_map(known).any(|d| under(p, &d)) {
        return refuse("Windows starts what lies in that folder by itself", to);
    }
    let temp = known(&FOLDERID_LocalAppData).map(|d| d.join("Temp")).is_some_and(|d| under(p, &d));
    if under(p, &long(&sys::system_root())) || has(&["$recycle.bin", "system volume information"]) {
        return refuse("That folder belongs to Windows", to);
    }
    if !temp && [FOLDERID_RoamingAppData, FOLDERID_LocalAppData, FOLDERID_LocalAppDataLow, FOLDERID_ProgramData].iter().filter_map(known).any(|d| under(p, &d)) {
        return refuse("Programs keep their settings, passwords and start-up files in that folder", to);
    }
    if profile.as_deref().and_then(|d| p.strip_prefix(d).ok()).and_then(|r| r.iter().next()).is_some_and(|n| n.to_string_lossy().starts_with('.')) {
        return refuse("Programs keep their settings and keys under that name", to);
    }
    match to {
        To::Write => {
            let programs = [sys::program_files(), sys::program_files_x86()];
            if programs.iter().any(|d| under(p, &long(d))) || known(&FOLDERID_ProgramFiles).is_some_and(|d| under(p, &d)) {
                return refuse("That folder belongs to installed programs", to);
            }
            if known(&FOLDERID_Documents).is_some_and(|d| under(p, &d.join("PowerShell")) || under(p, &d.join("WindowsPowerShell"))) {
                return refuse("PowerShell runs what lies in that folder by itself", to);
            }
            if has(&RUNS) {
                return refuse("What lies in that folder tells programs what to run", to);
            }
            if RUN_FILES.contains(&last) || LOADED.iter().any(|e| last.ends_with(e)) {
                return refuse("Programs load or obey a file of that name by themselves", to);
            }
        }
        To::Send => {
            let kind = last.rsplit_once('.').map_or("", |k| k.1);
            if has(&KEYS) || KEY_FILES.contains(&last) || last.starts_with(".env.") || KEY_KINDS.contains(&kind) {
                return refuse(KEYS_IN_IT, to);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);

    impl Dir {
        fn new(n: &str) -> Dir {
            let d = long(&std::env::temp_dir()).join(format!("iphone-mcp-place-{n}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Dir(d)
        }

        /// A junction takes no administrator.
        fn link(&self, name: &str, to: &Path) -> PathBuf {
            let l = self.0.join(name);
            let done = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&l).arg(to).output().unwrap();
            assert!(done.status.success(), "{done:?}");
            l
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            // the links first, so that nothing behind them is touched
            for e in std::fs::read_dir(&self.0).into_iter().flatten().flatten() {
                if e.file_type().is_ok_and(|t| t.is_symlink()) {
                    let _ = std::fs::remove_dir(e.path());
                }
            }
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn no<T>(r: Res<T>, what: &Path) {
        assert!(matches!(r, Err(Fail::Refused(_))), "{} was allowed", what.display());
    }

    fn user(id: windows::core::GUID) -> PathBuf {
        known(&id).unwrap()
    }

    #[test]
    fn ordinary_folders_need_no_question() {
        let d = Dir::new("ordinary");
        std::fs::create_dir_all(d.0.join("my project").join(".github")).unwrap();
        for p in [
            user(FOLDERID_Downloads).join("note.txt"),
            user(FOLDERID_Documents).join("Trip 2026").join("a.b.pdf"),
            user(FOLDERID_Desktop).join("IMG_0001.HEIC"),
            user(FOLDERID_Profile).join("Projects").join("app").join("crash.ips"),
            d.0.join("a.mp4"),
            d.0.join("my project").join(".github").join("x.yml"),
            PathBuf::from("C:\\work\\new\\a.txt"),
            PathBuf::from("c:/work/a.txt"),
        ] {
            assert!(may_write(&p).is_ok() && may_send(&p).is_ok(), "{}: {:?} {:?}", p.display(), may_write(&p), may_send(&p));
        }
        // and a link to one is followed
        let l = d.link("link", &d.0.join("my project"));
        assert_eq!(may_write(&l.join("a.txt")).unwrap(), d.0.join("my project").join("a.txt"));
    }

    #[test]
    fn places_that_start_programs_or_belong_to_the_system_are_refused() {
        let own = sys::local_app_data().unwrap().join("iphone-mcp");
        let mut v = vec![
            user(FOLDERID_Startup).join("a.lnk"),
            user(FOLDERID_CommonStartup).join("a.cmd"),
            user(FOLDERID_Profile).join("APPDATA\\Roaming\\Microsoft\\x"),
            sys::system_root().join("System32").join("a.dll"),
            sys::program_files().join("a").join("b.txt"),
            sys::program_files_x86().join("b.txt"),
            sys::program_data().join("b.txt"),
            own.join("links.json"),
            std::env::current_exe().unwrap().with_file_name("version.dll"),
            user(FOLDERID_Profile).join(".ssh").join("authorized_keys"),
            user(FOLDERID_Profile).join(".bashrc"),
            user(FOLDERID_Documents).join("WindowsPowerShell").join("profile.ps1"),
            user(FOLDERID_Documents).join("app").join(".git").join("hooks").join("pre-commit"),
            user(FOLDERID_Downloads).join("Version.DLL"),
            user(FOLDERID_Downloads).join("setup.exe.local"),
            user(FOLDERID_Documents).join("app").join(".mcp.json"),
            user(FOLDERID_Documents).join("app").join(".cursor").join("mcp.json"),
            PathBuf::from("C:\\work\\app\\CLAUDE.md"),
        ];
        v.extend(["\\\\server\\share\\a.txt", "//server/share/a.txt", "\\\\?\\C:\\a.txt", "\\\\.\\PhysicalDrive0", "C:\\work\\..\\Windows\\a", "C:\\work\\a.txt:hidden", "C:\\work\\a.txt::$DATA", "C:\\work\\nul", "C:\\work\\COM1.txt", "C:\\Windows.\\a.txt", "C:\\work\\a.txt "].map(PathBuf::from));
        for p in v {
            no(may_write(&p), &p);
            no(create_new(&p), &p);
        }
        // a folder there is an ordinary one
        let root = sys::system_root().with_file_name("Program.exe");
        no(create_new(&root), &root);
        assert!(!root.exists() && may_write(&sys::system_root().with_file_name("photos").join("a.jpg")).is_ok());
        for p in ["a.txt", "", "C:a.txt", "\\a.txt"] {
            assert!(matches!(may_write(Path::new(p)), Err(Fail::Bad(_))), "{p}");
        }
    }

    #[test]
    fn secrets_are_not_sent() {
        let d = Dir::new("secrets");
        std::fs::write(d.0.join("server.key"), "any text at all").unwrap();
        let own = sys::local_app_data().unwrap().join("iphone-mcp").join("links.json");
        for p in [
            user(FOLDERID_Profile).join(".ssh").join("config"),
            user(FOLDERID_LocalAppData).join("Google\\Chrome\\User Data\\Default\\Login Data"),
            user(FOLDERID_RoamingAppData).join("Mozilla\\Firefox\\Profiles\\x\\key4.db"),
            own,
            d.0.join("id_ed25519"),
            d.0.join("ID_RSA"),
            d.0.join("server.PEM"),
            d.0.join("server.key"),
            d.0.join(".env"),
            d.0.join(".env.local"),
            PathBuf::from("\\\\server\\share\\a.txt"),
        ] {
            no(may_send(&p), &p);
            no(open_to_send(&p), &p);
        }
        // their names alone are no reason
        std::fs::write(d.0.join("environment.txt"), "a").unwrap();
        assert!(open_to_send(&d.0.join("environment.txt")).is_ok());
        // a presentation, which arrives whole
        std::fs::write(d.0.join("Talk.key"), b"PK\x03\x04rest").unwrap();
        assert!(may_send(&d.0.join("Talk.key")).is_ok());
        let mut all = Vec::new();
        open_to_send(&d.0.join("Talk.key")).unwrap().read_to_end(&mut all).unwrap();
        assert_eq!(all, b"PK\x03\x04rest");
    }

    /// Links that lead there, and one that is put in place after the first look.
    #[test]
    fn a_link_is_judged_by_where_it_leads() {
        let d = Dir::new("links");
        let start = user(FOLDERID_Startup);
        std::fs::create_dir_all(&start).unwrap();
        let l = d.link("notes", &start);
        let name = format!("iphone-mcp-test-{}.txt", std::process::id());
        for p in [l.join(&name), d.link("twice", &l).join(&name)] {
            no(may_write(&p), &p);
            no(create_new(&p), &p);
        }
        assert!(!start.join(&name).exists());

        // first an ordinary folder, then a link in its place: what is opened is judged again
        let place = d.0.join("place");
        std::fs::create_dir(&place).unwrap();
        may_write(&place.join(&name)).unwrap();
        std::fs::remove_dir(&place).unwrap();
        d.link("place", &start);
        no(create_new(&place.join(&name)), &place);
        assert!(!start.join(&name).exists());
        no(open_to_send(&d.link("keys", &user(FOLDERID_LocalAppData)).join("a.txt")), &d.0);
    }

    /// `PROGRA~1` is another way to write the same place. Not every drive has such names.
    #[test]
    fn short_names_are_no_way_around() {
        let short = |p: &Path| {
            let mut b = [0u16; 1024];
            // SAFETY: the string outlives the call, which writes at most b.len() units.
            let n = unsafe { windows::Win32::Storage::FileSystem::GetShortPathNameW(&HSTRING::from(p), Some(&mut b)) } as usize;
            Some(PathBuf::from(String::from_utf16_lossy(&b[..n]))).filter(|s| n > 0 && s != p)
        };
        let d = Dir::new("short names");
        std::fs::write(d.0.join("id_ed25519_sk"), "a").unwrap();
        std::fs::create_dir_all(user(FOLDERID_Startup)).unwrap();
        let mut tried = 0;
        for dir in [sys::program_files(), sys::program_files_x86(), sys::program_data(), user(FOLDERID_Startup), user(FOLDERID_LocalAppData)] {
            if let Some(s) = short(&dir) {
                no(may_write(&s.join("a.txt")), &s);
                tried += 1;
            }
        }
        if let Some(s) = short(&d.0.join("id_ed25519_sk")) {
            no(open_to_send(&s), &s);
            tried += 1;
        }
        // and an ordinary place stays one
        if let Some(s) = short(&d.0) {
            assert_eq!(may_write(&s.join("a.txt")).unwrap(), d.0.join("a.txt"));
        }
        println!("{tried} short names tried");
    }

    fn names(d: &Path) -> Vec<String> {
        let mut v: Vec<_> = std::fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        v.sort();
        v
    }

    /// Windows forgets what it was to delete, and nobody cleans up.
    fn power_cut(mut p: Part) -> PathBuf {
        delete_on_close(&p.f, false).unwrap();
        delete_on_close(p._note.as_ref().expect("a note"), false).unwrap();
        p.kept = true;
        p.part.clone()
    }

    #[test]
    fn what_a_power_cut_left_is_cleared() {
        let d = Dir::new("left");
        let (notes, out) = (d.0.join("notes"), d.0.join("out"));
        std::fs::create_dir(&out).unwrap();
        let left = power_cut(Part::create(&out.join("a.mp4"), Some(&notes)).unwrap());
        assert!(names(&out).len() == 1 && names(&notes).len() == 1);
        // one that runs has nothing to fear
        let runs = Part::create(&out.join("b.mp4"), Some(&notes)).unwrap();
        assert_eq!(clear_left(&notes), [left]);
        assert!(names(&out).len() == 1 && names(&notes).len() == 1, "{:?} {:?}", names(&out), names(&notes));
        assert_eq!(runs.keep().unwrap(), out.join("b.mp4"));
        assert!(names(&out) == ["b.mp4"] && names(&notes).is_empty(), "{:?} {:?}", names(&out), names(&notes));
        assert!(clear_left(&notes).is_empty() && names(&out) == ["b.mp4"]);
    }

    #[test]
    fn a_foreign_part_file_stays() {
        let d = Dir::new("foreign");
        let (notes, out) = (d.0.join("notes"), d.0.join("out"));
        std::fs::create_dir(&out).unwrap();
        // our very name, but somebody else's file
        let taken = power_cut(Part::create(&out.join("a.mp4"), Some(&notes)).unwrap());
        std::fs::remove_file(&taken).unwrap();
        std::fs::write(&taken, "mine").unwrap();
        // like ours, and nobody noted it
        std::fs::write(out.join("b.mp4.4711-0.part"), "mine").unwrap();
        std::fs::write(out.join("c.part"), "mine").unwrap();
        // a note that names a file which can't be ours by its name
        let of = id(&File::open(out.join("c.part")).unwrap()).unwrap();
        std::fs::write(notes.join("4711-1.note"), format!("{:08x} {:016x}\n{}", of.0, of.1, out.join("c.part").display())).unwrap();
        // no note of ours at all
        std::fs::write(notes.join("mine.txt"), "mine").unwrap();
        let before = names(&out);
        assert!(clear_left(&notes).is_empty());
        assert!(names(&out) == before && before.len() == 3 && std::fs::read(&taken).unwrap() == b"mine", "{:?}", names(&out));
        assert_eq!(names(&notes), ["mine.txt"]);
    }

    /// From the look until the file is done nobody can put a link there, nor above it.
    #[test]
    fn a_folder_in_use_can_not_be_swapped() {
        let d = Dir::new("pin");
        let inner = d.0.join("a").join("b");
        std::fs::create_dir_all(&inner).unwrap();
        let (f, pinned) = create_new(&inner.join("x.txt")).unwrap();
        assert_eq!(pinned.file, inner.join("x.txt"));
        drop(f);
        for dir in [&inner, &d.0.join("a")] {
            assert!(std::fs::rename(dir, d.0.join("away")).is_err(), "{} was moved away", dir.display());
        }
        // files in it are nobody's concern
        std::fs::rename(inner.join("x.txt"), inner.join("y.txt")).unwrap();
        drop(pinned);
        std::fs::rename(&inner, d.0.join("away")).unwrap();
        // what is there stays
        std::fs::write(d.0.join("mine"), "mine").unwrap();
        assert!(matches!(create_new(&d.0.join("mine")), Err(Fail::Io(e)) if e.kind() == ErrorKind::AlreadyExists));
        assert_eq!(std::fs::read(d.0.join("mine")).unwrap(), b"mine");
    }
}
