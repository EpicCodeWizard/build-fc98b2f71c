//! A folder only administrators can write, in %ProgramData%, where any user may otherwise add
//! files and make folders. Everything the elevated helper later acts on lives in one.
//!
//! Each folder on the way is opened without following links and held, so nobody can swap it. One
//! that belongs to somebody else is never used: that account could undo any protection we add. Nor may it
//! block us, as every account can make one there: it gets another name, with all that is in it.

use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use pipe::win::{self, Security, wide};
use windows::Win32::Foundation::*;
use windows::Win32::Security::Authorization::*;
use windows::Win32::Security::*;
use windows::Win32::Storage::FileSystem::*;
use windows::core::PCWSTR;

/// Who may own things there, and the access list they get.
#[derive(Clone, Debug)]
pub struct Trust {
    owners: Vec<String>,
    /// `|` marks where a folder's inheritance flags go.
    dacl: String,
}

impl Trust {
    /// SYSTEM and Administrators: everything. Users: read.
    pub fn admins() -> Trust {
        Trust { owners: vec![win::ADMINISTRATORS.into(), win::SYSTEM.into()], dacl: "O:BAD:PAI(A;|;FA;;;SY)(A;|;FA;;;BA)(A;|;0x1200a9;;;BU)".into() }
    }

    /// For tests: this user in place of the administrators.
    #[cfg(test)]
    pub fn me() -> Trust {
        let me = win::user_sid().unwrap();
        Trust { dacl: format!("O:{me}D:PAI(A;|;FA;;;{me})"), owners: vec![me, win::ADMINISTRATORS.into()] }
    }

    fn sddl(&self, folder: bool) -> String {
        self.dacl.replace('|', if folder { "OICI" } else { "" })
    }

    fn owns(&self, sid: &str) -> bool {
        self.owners.iter().any(|o| o == sid)
    }
}

#[derive(Debug)]
pub struct Folder {
    path: PathBuf,
    // no FILE_SHARE_DELETE: none of these can be renamed or removed while we work
    held: Vec<File>,
    trust: Arc<Trust>,
}

fn at(p: &Path, what: &str, e: impl std::fmt::Display) -> String {
    format!("{what} {}: {e}", p.display())
}

fn open(p: &Path, access: u32, share: FILE_SHARE_MODE, how: FILE_CREATION_DISPOSITION, flags: FILE_FLAGS_AND_ATTRIBUTES, sa: Option<&Security>) -> windows::core::Result<File> {
    let w = wide(&p.to_string_lossy());
    let sa = sa.map(Security::attributes);
    // SAFETY: strings and attributes outlive the call; the handle goes to a File at once.
    unsafe {
        let h = CreateFileW(PCWSTR(w.as_ptr()), access, share, sa.as_ref().map(std::ptr::from_ref), how, flags | FILE_FLAG_OPEN_REPARSE_POINT, None)?;
        Ok(File::from_raw_handle(h.0))
    }
}

fn handle(f: &File) -> HANDLE {
    HANDLE(f.as_raw_handle())
}

fn info(f: &File) -> Result<BY_HANDLE_FILE_INFORMATION, String> {
    let mut i = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: an open handle and an out struct.
    unsafe { GetFileInformationByHandle(handle(f), &mut i) }.map_err(|e| e.to_string())?;
    Ok(i)
}

/// An account outside `trust` may write, delete or re-permission this.
fn others_may_write(f: &File, trust: &Trust) -> Result<bool, String> {
    let mut acl: *mut ACL = std::ptr::null_mut();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    const WRITES: u32 = 0x2 | 0x4 | 0x1_0000 | 0x4_0000 | 0x8_0000 | 0x1000_0000 | 0x4000_0000;
    // SAFETY: `acl` and its entries live in `sd`, freed at the end; entries are read by their type.
    unsafe {
        let r = GetSecurityInfo(handle(f), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, None, None, Some(&mut acl), None, Some(&mut sd));
        if r != ERROR_SUCCESS {
            return Err(format!("cannot read the access list (error {})", r.0));
        }
        // no list at all: everybody may do everything
        let mut open = acl.is_null();
        let count = if open { 0 } else { u32::from((*acl).AceCount) };
        for i in 0..count {
            let mut ace = std::ptr::null_mut();
            if GetAce(acl, i, &mut ace).is_err() {
                open = true;
                break;
            }
            let a = &*(ace as *const ACCESS_ALLOWED_ACE);
            let only_children = u32::from(a.Header.AceFlags) & INHERIT_ONLY_ACE.0 != 0;
            // 0: allow, 1: deny; anything else is too unusual to trust
            let writes = match a.Header.AceType {
                0 => a.Mask & WRITES != 0,
                1 => false,
                _ => true,
            };
            if writes && !only_children {
                let who = win::sid_string(PSID((&raw const a.SidStart) as *mut _));
                open |= !who.is_ok_and(|w| trust.owns(&w));
            }
        }
        LocalFree(Some(HLOCAL(sd.0)));
        Ok(open)
    }
}

fn protect(f: &File, sddl: &str) -> Result<(), String> {
    let sd = Security::from_sddl(sddl)?;
    let (mut has, mut defaulted, mut acl) = (false.into(), false.into(), std::ptr::null_mut());
    // SAFETY: the list lives in `sd` until after it was copied to the object.
    unsafe {
        GetSecurityDescriptorDacl(PSECURITY_DESCRIPTOR(sd.attributes().lpSecurityDescriptor), &mut has, &mut acl, &mut defaulted).map_err(|e| e.to_string())?;
        let r = SetSecurityInfo(handle(f), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION, None, None, Some(acl), None);
        if r != ERROR_SUCCESS { Err(format!("cannot protect it (error {})", r.0)) } else { Ok(()) }
    }
}

fn missing(e: &windows::core::Error) -> bool {
    e.code() == ERROR_FILE_NOT_FOUND.to_hresult() || e.code() == ERROR_PATH_NOT_FOUND.to_hresult()
}

/// Why a folder can't be used, and whether that is because it isn't ours.
enum Foreign {
    Yes(String),
    No(String),
}

impl From<String> for Foreign {
    fn from(e: String) -> Foreign {
        Foreign::No(e)
    }
}

/// Gives something that isn't ours another name, itself and not what a link leads to. Nothing in it is read or changed. For an
/// administrator this works whatever its owner allows; only a program that has it open can prevent it.
fn set_aside(p: &Path, trust: &Trust) -> Result<(), String> {
    // without them the owner's access list decides
    for right in ["SeBackupPrivilege", "SeRestorePrivilege"] {
        winbase::elevate::enable(right);
    }
    let access = DELETE.0 | READ_CONTROL.0 | FILE_READ_ATTRIBUTES.0;
    let f = open(p, access, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, None).map_err(|e| e.to_string())?;
    let i = info(&f)?;
    // looked at again on this very handle, which is what gets the name
    if usable(&i) && trust.owns(&win::owner_of(handle(&f), SE_FILE_OBJECT)?) {
        return Ok(());
    }
    let mut to = p.as_os_str().to_owned();
    to.push(format!(".not-ours-{}", &win::random_token()[..8]));
    let to = wide(&to.to_string_lossy());
    let room = std::mem::offset_of!(FILE_RENAME_INFO, FileName) + to.len() * 2;
    // aligned as the struct is
    let mut buf = vec![0u64; room.div_ceil(8)];
    let r = buf.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // SAFETY: the buffer holds the struct and the whole name behind it, zeros included; the handle has the right to do it.
    unsafe {
        (*r).FileNameLength = ((to.len() - 1) * 2) as u32;
        std::ptr::copy_nonoverlapping(to.as_ptr(), (&raw mut (*r).FileName).cast(), to.len());
        SetFileInformationByHandle(handle(&f), FileRenameInfo, r.cast(), room as u32)
    }
    .map_err(|e| e.to_string())
}

/// A folder, and no link to one.
fn usable(i: &BY_HANDLE_FILE_INFORMATION) -> bool {
    i.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0 && i.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0
}

impl Folder {
    /// Opens `base\parts..`, protecting every part. `create`: makes what is missing; without it,
    /// Ok(None) when something is. `base` is Windows' own and trusted.
    pub fn open(base: &Path, parts: &[&str], trust: Trust, create: bool) -> Result<Option<Folder>, String> {
        let mut f = Folder { path: base.to_path_buf(), held: Vec::new(), trust: Arc::new(trust) };
        for p in parts {
            if !f.enter(p, create)? {
                return Ok(None);
            }
        }
        Ok(Some(f))
    }

    /// `create`: what stands in the way there is set aside, a few times at most, as its owner can put it there again.
    fn enter(&mut self, name: &str, create: bool) -> Result<bool, String> {
        let mut tries = 3;
        loop {
            let e = match self.enter_once(name, create) {
                Err(Foreign::Yes(e)) if create && tries > 0 => e,
                Err(Foreign::Yes(e) | Foreign::No(e)) => return Err(e),
                Ok(there) => return Ok(there),
            };
            tries -= 1;
            if let Err(why) = set_aside(&self.path.join(name), &self.trust) {
                return Err(format!("{e}. It could not be moved out of the way ({why}): restart the PC, then try again"));
            }
        }
    }

    fn enter_once(&mut self, name: &str, create: bool) -> Result<bool, Foreign> {
        let p = self.path.join(name);
        if create {
            let sd = Security::from_sddl(&self.trust.sddl(true))?;
            let w = wide(&p.to_string_lossy());
            // SAFETY: strings and attributes outlive the call.
            match unsafe { CreateDirectoryW(PCWSTR(w.as_ptr()), Some(&sd.attributes())) } {
                Err(e) if e.code() != ERROR_ALREADY_EXISTS.to_hresult() => return Err(at(&p, "cannot make", e).into()),
                _ => {}
            }
        }
        let access = READ_CONTROL.0 | WRITE_DAC.0 | FILE_READ_ATTRIBUTES.0;
        let d = match open(&p, access, FILE_SHARE_READ | FILE_SHARE_WRITE, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, None) {
            Ok(d) => d,
            Err(e) if missing(&e) => return Ok(false),
            // nobody shuts administrators out of a folder of ours
            Err(e) if e.code() == ERROR_ACCESS_DENIED.to_hresult() => return Err(Foreign::Yes(at(&p, "cannot open", e))),
            Err(e) => return Err(at(&p, "cannot open", e).into()),
        };
        let i = info(&d).map_err(|e| at(&p, "cannot check", e))?;
        if !usable(&i) {
            return Err(Foreign::Yes(at(&p, "refusing", "it is a link or a file, not a folder")));
        }
        if !self.trust.owns(&win::owner_of(handle(&d), SE_FILE_OBJECT)?) {
            return Err(Foreign::Yes(at(&p, "refusing", "it belongs to another account")));
        }
        // also repairs one made with the inherited list, which lets every user add files
        protect(&d, &self.trust.sddl(true)).map_err(|e| at(&p, "folder", e))?;
        self.held.push(d);
        self.path = p;
        Ok(true)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A file's content. Ok(None): there is none. Err: there is one nobody should believe.
    pub fn read(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        let p = self.path.join(name);
        let mut f = match open(&p, GENERIC_READ.0, FILE_SHARE_READ, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None) {
            Ok(f) => f,
            Err(e) if missing(&e) => return Ok(None),
            Err(e) => return Err(at(&p, "cannot open", e)),
        };
        self.check(&f).map_err(|e| at(&p, "refusing", e))?;
        let mut v = Vec::new();
        (&mut f).take(1 << 20).read_to_end(&mut v).map_err(|e| at(&p, "cannot read", e))?;
        Ok(Some(v))
    }

    /// A plain file with one name, ours, that nobody else may write.
    fn check(&self, f: &File) -> Result<(), String> {
        let i = info(f)?;
        if i.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_DIRECTORY.0) != 0 {
            return Err("it is a link or a folder".into());
        }
        if i.nNumberOfLinks != 1 {
            return Err("it has a second name".into());
        }
        if !self.trust.owns(&win::owner_of(handle(f), SE_FILE_OBJECT)?) {
            return Err("it belongs to another account".into());
        }
        if others_may_write(f, &self.trust)? {
            return Err("other accounts may write it".into());
        }
        Ok(())
    }

    /// A new file, flushed to the disk. Whatever had the name is removed first, never written to.
    pub fn create(&self, name: &str, data: &[u8]) -> Result<(), String> {
        let p = self.path.join(name);
        self.remove(name)?;
        let sd = Security::from_sddl(&self.trust.sddl(false))?;
        let mut f = open(&p, GENERIC_WRITE.0, FILE_SHARE_NONE, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, Some(&sd)).map_err(|e| at(&p, "cannot make", e))?;
        f.write_all(data).and_then(|()| f.sync_all()).map_err(|e| at(&p, "cannot write", e))
    }

    /// Replaces a file in one step: after a crash there is the old one or the new one, whole.
    pub fn replace(&self, name: &str, data: &[u8]) -> Result<(), String> {
        let new = format!("{name}.new");
        self.create(&new, data)?;
        if self.path.join(name).is_dir() {
            // nothing of ours, and a rename can't replace it
            self.remove(name)?;
        }
        let (from, to) = (wide(&self.path.join(&new).to_string_lossy()), wide(&self.path.join(name).to_string_lossy()));
        // SAFETY: both strings outlive the call.
        unsafe { MoveFileExW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr()), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) }
            .map_err(|e| at(&self.path.join(name), "cannot replace", e))
    }

    /// Removes whatever has this name: a file, a link itself, or a folder and what is in it,
    /// without following links. Users could plant any of them while the folder was open. Fine
    /// when there is nothing.
    pub fn remove(&self, name: &str) -> Result<(), String> {
        let p = self.path.join(name);
        match std::fs::remove_file(&p).or_else(|_| std::fs::remove_dir(&p)).or_else(|_| std::fs::remove_dir_all(&p)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(at(&p, "cannot remove", e)),
            _ => Ok(()),
        }
    }

    /// An empty subfolder, whatever was there before.
    pub fn fresh(&self, name: &str) -> Result<Folder, String> {
        self.remove(name)?;
        self.sub(name)
    }

    pub fn sub(&self, name: &str) -> Result<Folder, String> {
        let mut f = Folder { path: self.path.clone(), held: Vec::new(), trust: self.trust.clone() };
        f.enter(name, true)?;
        Ok(f)
    }

    /// Opens a file so that nobody, we included, can change or replace it until the result is
    /// dropped, and checks that it holds exactly `data`.
    pub fn pin(&self, name: &str, data: &[u8]) -> Result<File, String> {
        let p = self.path.join(name);
        let mut f = open(&p, GENERIC_READ.0, FILE_SHARE_READ, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None).map_err(|e| at(&p, "cannot open", e))?;
        self.check(&f).map_err(|e| at(&p, "refusing", e))?;
        let mut v = Vec::new();
        (&mut f).take(data.len() as u64 + 1).read_to_end(&mut v).map_err(|e| at(&p, "cannot read", e))?;
        if v != data { Err(at(&p, "refusing", "it was changed")) } else { Ok(f) }
    }
}

/// Reads a whole file through one handle, never through a link.
pub fn read_plain(p: &Path) -> Result<Vec<u8>, String> {
    let mut f = open(p, GENERIC_READ.0, FILE_SHARE_READ, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None).map_err(|e| at(p, "cannot open", e))?;
    if info(&f)?.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(at(p, "refusing", "it is a link"));
    }
    let mut v = Vec::new();
    (&mut f).take(4 << 20).read_to_end(&mut v).map_err(|e| at(p, "cannot read", e))?;
    Ok(v)
}

/// Writes a new file; a link that has the name already is an error, not a way elsewhere.
pub fn write_new(p: &Path, data: &[u8]) -> Result<(), String> {
    let mut f = open(p, GENERIC_WRITE.0, FILE_SHARE_NONE, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, None).map_err(|e| at(p, "cannot make", e))?;
    f.write_all(data).map_err(|e| at(p, "cannot write", e))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("iphone-mcp-{name}-{}", win::random_token()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn acl_open(p: &Path) -> bool {
        let f = open(p, READ_CONTROL.0, FILE_SHARE_READ | FILE_SHARE_WRITE, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, None).unwrap();
        others_may_write(&f, &Trust::me()).unwrap()
    }

    pub fn grant(p: &Path, entry: &str) {
        let o = std::process::Command::new("icacls").arg(p).args(["/grant", entry]).output().unwrap();
        assert!(o.status.success(), "{o:?}");
    }

    #[test]
    fn makes_and_repairs_protected_folders() {
        let base = tmp("folder");
        assert!(Folder::open(&base, &["a", "b"], Trust::me(), false).unwrap().is_none());
        // as the older code left it: made with a list that lets everybody add files
        std::fs::create_dir(base.join("a")).unwrap();
        grant(&base.join("a"), "*S-1-1-0:(OI)(CI)F");
        assert!(acl_open(&base.join("a")));
        let f = Folder::open(&base, &["a", "b"], Trust::me(), true).unwrap().unwrap();
        assert!(!acl_open(&base.join("a")) && !acl_open(&base.join(r"a\b")));
        assert!(std::fs::rename(base.join("a"), base.join("z")).is_err(), "held");
        f.replace("s", b"one").unwrap();
        f.replace("s", b"two").unwrap();
        assert_eq!(f.read("s").unwrap().unwrap(), b"two");
        assert_eq!(f.read("none").unwrap(), None);
        assert!(!acl_open(&f.path().join("s")) && !f.path().join("s.new").exists());
        drop(f);
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn refuses_links_strangers_and_open_files() {
        let base = tmp("refuse");
        let f = Folder::open(&base, &["a"], Trust::me(), true).unwrap().unwrap();
        // owned by this user, where only administrators are trusted
        if !winbase::elevate::is_elevated() {
            let admins = Trust { dacl: Trust::me().dacl, ..Trust::admins() };
            assert!(Folder::open(&base, &["a"], admins, true).unwrap_err().contains("another account"));
        }
        std::fs::create_dir(base.join("target")).unwrap();
        let j = base.join("j");
        assert!(std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&j).arg(base.join("target")).output().unwrap().status.success());
        assert!(Folder::open(&base, &["j"], Trust::me(), false).unwrap_err().contains("link"));
        std::fs::write(base.join("file"), b"").unwrap();
        assert!(Folder::open(&base, &["file"], Trust::me(), false).is_err());
        assert!(!base.join(r"target\x").exists());

        f.create("s", b"x").unwrap();
        std::fs::hard_link(f.path().join("s"), base.join("second")).unwrap();
        assert!(f.read("s").unwrap_err().contains("second name"));
        // writing replaces the name and leaves the linked file alone
        f.replace("s", b"y").unwrap();
        assert_eq!(std::fs::read(base.join("second")).unwrap(), b"x");
        grant(&f.path().join("s"), "*S-1-1-0:M");
        assert!(f.read("s").unwrap_err().contains("may write"));
        std::fs::remove_dir(&j).unwrap();
        drop(f);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// Every account can make this folder in %ProgramData% before we do. It must neither be used nor keep us from working.
    #[test]
    fn what_stands_in_the_way_is_set_aside_as_it_is() {
        let base = tmp("aside");
        std::fs::create_dir(base.join("target")).unwrap();
        std::fs::write(base.join(r"target\keep"), b"x").unwrap();
        assert!(std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(base.join("a")).arg(base.join("target")).output().unwrap().status.success());
        std::fs::write(base.join("file"), b"theirs").unwrap();
        for name in ["a", "file"] {
            let f = Folder::open(&base, &[name, "x"], Trust::me(), true).unwrap().unwrap();
            f.create("s", b"ours").unwrap();
            assert!(usable(&info(&open(&base.join(name), FILE_READ_ATTRIBUTES.0, FILE_SHARE_READ | FILE_SHARE_WRITE, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, None).unwrap()).unwrap()));
        }
        assert_eq!(std::fs::read_dir(base.join("target")).unwrap().count(), 1, "the link was followed");
        let aside: Vec<_> = std::fs::read_dir(&base).unwrap().flatten().map(|e| e.path()).filter(|p| p.to_string_lossy().contains(".not-ours-")).collect();
        assert_eq!(aside.len(), 2, "{aside:?}");
        assert!(aside.iter().any(|p| std::fs::read(p).is_ok_and(|b| b == b"theirs")) && aside.iter().any(|p| p.join("keep").exists()), "nothing of it is lost");
        // one that a program has open can't be moved, and then the user hears what to do
        let theirs = base.join("held");
        std::fs::write(&theirs, b"").unwrap();
        let held = std::os::windows::fs::OpenOptionsExt::share_mode(std::fs::OpenOptions::new().read(true), 3).open(&theirs).unwrap();
        assert!(Folder::open(&base, &["held"], Trust::me(), true).unwrap_err().contains("restart the PC"));
        drop(held);
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn planted_folders_and_links_block_no_write() {
        let base = tmp("plantdir");
        let f = Folder::open(&base, &["d"], Trust::me(), true).unwrap().unwrap();
        std::fs::create_dir(base.join("target")).unwrap();
        std::fs::write(base.join(r"target\keep"), b"x").unwrap();
        for name in ["s", "s.new"] {
            std::fs::create_dir_all(f.path().join(name).join("deep")).unwrap();
            std::fs::write(f.path().join(name).join(r"deep\x"), b"").unwrap();
        }
        f.replace("s", b"one").unwrap();
        for name in ["s.new", "pkg"] {
            assert!(std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(f.path().join(name)).arg(base.join("target")).output().unwrap().status.success());
        }
        f.replace("s", b"two").unwrap();
        assert_eq!(f.read("s").unwrap().unwrap(), b"two");
        assert!(std::fs::read_dir(f.fresh("pkg").unwrap().path()).unwrap().next().is_none());
        assert!(base.join(r"target\keep").exists(), "the link was followed");
        drop(f);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// A file planted under the name we are about to write.
    #[test]
    fn a_planted_file_is_replaced_and_a_pinned_one_cannot_change() {
        let base = tmp("plant");
        let f = Folder::open(&base, &["pkg"], Trust::me(), true).unwrap().unwrap();
        let p = f.path().join("x.inf");
        std::fs::write(&p, b"evil").unwrap();
        grant(&p, "*S-1-1-0:F");
        f.create("x.inf", b"good").unwrap();
        assert!(!acl_open(&p));
        assert!(f.pin("x.inf", b"other").is_err());
        let pin = f.pin("x.inf", b"good").unwrap();
        assert!(std::fs::write(&p, b"evil").is_err() && std::fs::remove_file(&p).is_err());
        assert_eq!(std::fs::read(&p).unwrap(), b"good");
        drop((pin, f));
        std::fs::remove_dir_all(&base).unwrap();
    }
}
