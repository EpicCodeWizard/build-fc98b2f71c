//! Finding files on the phone and copying them: counts before names, whole copies or errors.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::os::windows::ffi::OsStrExt;
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use phone::{FileAsk, FileItem, Kind, Listing, PullHow, Pulled, Saved};
use proto::{Code, Error, Result};
use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
use windows::Win32::Storage::FileSystem::DELETE;

use crate::afc::{device_path, Afc, Stat};
use crate::error::*;
use crate::{app_path, stamp, windows_name, Phone};

type Res<T> = std::result::Result<T, Fail>;

const LISTED: usize = 20;
const LISTED_MOST: usize = 200;
/// Files in one copy.
const COPIED_MOST: usize = 200;
const BYTES_MOST: u64 = 2 << 30;
const TRIES: u32 = 3;
/// What Windows allows for one name.
const NAME_MOST: usize = 255;

/// The user's pictures, and what iOS keeps about them.
pub fn is_photo_path(app: Option<&str>, path: &str) -> bool {
    let first = path.replace('\\', "/").split('/').find(|p| !p.is_empty() && *p != ".").unwrap_or("").to_ascii_uppercase();
    app.is_none() && (first.is_empty() || first == "DCIM" || first.starts_with("PHOTO"))
}

/// `*` and `?`, ignoring case.
pub(crate) fn fits(pattern: &str, name: &str) -> bool {
    let (p, n): (Vec<char>, Vec<char>) = (pattern.to_lowercase().chars().collect(), name.to_lowercase().chars().collect());
    let (mut i, mut j) = (0, 0);
    // where the last star was, and how much it has taken
    let mut star = None;
    while j < n.len() {
        if p.get(i) == Some(&'*') {
            star = Some((i, j));
            i += 1;
        } else if p.get(i).is_some_and(|c| *c == '?' || *c == n[j]) {
            (i, j) = (i + 1, j + 1);
        } else if let Some((at, took)) = star {
            star = Some((at, took + 1));
            (i, j) = (at + 1, took + 1);
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

fn ext(name: &str) -> String {
    let last = name.rsplit('/').next().unwrap_or(name);
    last.rsplit_once('.').filter(|(stem, _)| !stem.is_empty()).map(|(_, e)| e.to_uppercase()).unwrap_or_default()
}

/// `100APPLE/IMG_0012` for all of IMG_0012.HEIC, .MOV, .AAE and the edited IMG_E0012.HEIC.
fn stem(name: &str) -> String {
    let (dir, last) = name.rsplit_once('/').unwrap_or(("", name));
    let s = last.rsplit_once('.').map_or(last, |s| s.0);
    let s = match s.strip_prefix("IMG_E") {
        Some(n) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => format!("IMG_{n}"),
        _ => s.to_owned(),
    };
    format!("{dir}/{s}")
}

struct Item {
    name: String,
    dir: bool,
    size: u64,
    made: Option<i64>,
    changed: Option<i64>,
    parts: Vec<(String, Stat)>,
}

/// One entry per picture in the photo folder, else one per file.
fn group(all: Vec<(String, Stat)>, photos: bool) -> Vec<Item> {
    let mut v: Vec<Item> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for (name, s) in all {
        let key = if photos && s.file { stem(&name) } else { name.clone() };
        let i = *at.entry(key).or_insert_with(|| {
            v.push(Item { name: name.clone(), dir: s.dir, size: 0, made: None, changed: None, parts: Vec::new() });
            v.len() - 1
        });
        let i = &mut v[i];
        i.size += if s.dir { 0 } else { s.size };
        // when the first part was made, and the last was changed
        i.made = [i.made, s.made].into_iter().flatten().min();
        i.changed = i.changed.max(s.modified);
        i.parts.push((name, s));
    }
    // named after the picture, not after its film or the list of its edits
    for i in &mut v {
        if let Some((n, _)) = i.parts.iter().find(|(n, _)| !matches!(&*ext(n), "AAE" | "MOV")) {
            i.name = n.clone();
        }
    }
    v
}

/// Those asked for, newest first when that was asked for or the photo folder is meant, else by name.
fn select(all: Vec<(String, Stat)>, ask: &FileAsk, photos: bool) -> Vec<Item> {
    let last = |n: &str| n.rsplit('/').next().unwrap_or(n).to_owned();
    let mut v = group(all, photos);
    v.retain(|i| {
        let named = ask.names.is_empty() || i.parts.iter().any(|(n, _)| ask.names.contains(n));
        let matches = ask.matching.as_ref().is_none_or(|m| i.parts.iter().any(|(n, _)| fits(m, &last(n))));
        let since = ask.since.is_none_or(|t| i.made.or(i.changed).is_some_and(|m| m.div_euclid(1_000_000_000) >= t));
        named && matches && since
    });
    if photos || ask.newest.is_some() || ask.since.is_some() {
        v.sort_by(|a, b| b.made.or(b.changed).cmp(&a.made.or(a.changed)).then_with(|| b.name.cmp(&a.name)));
    }
    if let Some(n) = ask.newest {
        v.retain(|i| !i.dir);
        v.truncate(n);
    }
    v
}

fn narrowed(ask: &FileAsk) -> bool {
    ask.newest.is_some() || ask.since.is_some() || ask.matching.is_some() || !ask.names.is_empty()
}

fn listing(all: Vec<(String, Stat)>, ask: &FileAsk, photos: bool) -> Listing {
    let mut l = Listing::default();
    let mut kinds: BTreeMap<String, (usize, u64)> = BTreeMap::new();
    for (n, s) in &all {
        if s.dir {
            l.folders += 1;
            continue;
        }
        l.unknown += !s.file as usize;
        l.files += 1;
        l.bytes += s.size;
        let k = kinds.entry(ext(n)).or_default();
        *k = (k.0 + 1, k.1 + s.size);
    }
    l.kinds = kinds.into_iter().map(|(ext, (count, bytes))| Kind { ext, count, bytes }).collect();
    l.kinds.sort_by_key(|k| std::cmp::Reverse(k.count));
    let v = select(all, ask, photos);
    l.found = v.len();
    l.counts_only = photos && !narrowed(ask);
    if !l.counts_only {
        let most = ask.limit.unwrap_or(LISTED).clamp(1, LISTED_MOST);
        l.items = v
            .into_iter()
            .take(most)
            .map(|i| FileItem {
                parts: if i.parts.len() > 1 { i.parts.into_iter().map(|p| p.0).collect() } else { Vec::new() },
                name: i.name,
                dir: i.dir,
                size: i.size,
                made: i.made.map(stamp),
                changed: i.changed.map(stamp),
            })
            .collect();
    }
    l
}

/// Everything in a folder. The photo folder keeps its pictures one level down.
async fn gather(a: &mut Afc, path: &str, photos: bool) -> Res<Vec<(String, Stat)>> {
    match a.stat(path).await? {
        Some(s) if s.file => return Err(bad("That is a file, not a folder.").into()),
        Some(_) => {}
        None => return Err(bad("There is no such folder on the iPhone.").into()),
    }
    let mut all = a.list(path).await?;
    if photos && path.trim_matches('/').eq_ignore_ascii_case("DCIM") {
        for (dir, s) in std::mem::take(&mut all) {
            match s.dir {
                true if dir.starts_with('.') => {}
                true => all.extend(a.list(&format!("{path}/{dir}")).await?.into_iter().map(|(n, s)| (format!("{dir}/{n}"), s))),
                false => all.push((dir, s)),
            }
        }
    }
    Ok(all)
}

/// As Windows takes it past 260 characters. `p` is absolute, with backslashes and without `.` or `..`.
fn verbatim(p: &Path) -> windows::core::HSTRING {
    let Some(s) = p.to_str().filter(|s| !s.starts_with(r"\\?\")) else { return p.into() };
    match s.strip_prefix(r"\\") {
        Some(share) => format!(r"\\?\UNC\{share}"),
        None => format!(r"\\?\{s}"),
    }
    .into()
}

/// Whether Windows is to delete the file when its last handle closes, which it also does when we die.
fn delete_on_close(f: &File, on: bool) -> windows::core::Result<()> {
    use windows::Win32::Storage::FileSystem::{FileDispositionInfo, SetFileInformationByHandle, FILE_DISPOSITION_INFO};
    let info = FILE_DISPOSITION_INFO { DeleteFile: on };
    // SAFETY: the handle is open, and `info` is what this class takes, of the size given.
    unsafe { SetFileInformationByHandle(windows::Win32::Foundation::HANDLE(f.as_raw_handle()), FileDispositionInfo, std::ptr::from_ref(&info).cast(), size_of_val(&info) as u32) }
}

/// A copy on its way: another name until it is complete, so that a half one is never taken for a file. What exists is
/// never replaced.
pub(crate) struct NewFile {
    pub f: File,
    part: PathBuf,
    to: PathBuf,
    done: bool,
    /// Windows deletes the part file by itself if we don't get to `keep`.
    marked: bool,
    /// Keeps its folder what it is until the file has its name.
    _folder: winbase::place::Pinned,
}

impl NewFile {
    /// `name` is for when `to` is a folder.
    pub fn create(to: &Path, name: &str) -> Result<NewFile> {
        let new = |e| place("create the file", e);
        // before anything else looks there: a look at a network share is a visit
        winbase::place::may_write(to).map_err(new)?;
        let to = if to.is_dir() { to.join(windows_name(name)) } else { to.to_owned() };
        let folder = winbase::place::pin(&to).map_err(new)?;
        let to = folder.file.clone();
        if to.exists() {
            return Err(local("create the file", std::io::ErrorKind::AlreadyExists.into()));
        }
        let mut part = to.clone().into_os_string();
        part.push(format!(".{:08x}.part", uuid::Uuid::new_v4().as_fields().0));
        let part = PathBuf::from(part);
        // said now, not after all of it has come
        if part.file_name().is_some_and(|n| n.encode_wide().count() > NAME_MOST) {
            return Err(bad("The file name is too long for this PC. Give a shorter one."));
        }
        // DELETE, to mark it through this handle
        let access = GENERIC_READ.0 | GENERIC_WRITE.0 | DELETE.0;
        let f = File::options().write(true).create_new(true).access_mode(access).open(&part).map_err(|e| local("create the file", e))?;
        winbase::place::check_new(&f, &part).map_err(new)?;
        // some network drives can't, and there a part file may stay after a crash
        let marked = delete_on_close(&f, true).is_ok();
        Ok(NewFile { f, part, to, done: false, marked, _folder: folder })
    }

    /// Under its real name from now on.
    pub fn keep(mut self, changed: Option<i64>) -> Result<PathBuf> {
        let wrong = |e| local("write the file", e);
        self.f.flush().map_err(wrong)?;
        if let Some(t) = changed.and_then(|n| u64::try_from(n).ok()) {
            // a date is not worth failing for
            let _ = self.f.set_modified(UNIX_EPOCH + Duration::from_nanos(t));
        }
        if self.marked {
            delete_on_close(&self.f, false).map_err(|e| local("write the file", std::io::Error::from_raw_os_error(e.code().0 & 0xffff)))?;
        }
        // `std::fs::rename` replaces what is there. This doesn't, and leaves nothing half done
        let (from, to) = (verbatim(&self.part), verbatim(&self.to));
        // SAFETY: two strings that outlive the call.
        unsafe { windows::Win32::Storage::FileSystem::MoveFileExW(&from, &to, Default::default()) }.map_err(|e| {
            // Windows' own number for it, without its HRESULT dressing
            local("create the file", std::io::Error::from_raw_os_error(e.code().0 & 0xffff))
        })?;
        self.done = true;
        Ok(self.to.clone())
    }
}

impl Drop for NewFile {
    fn drop(&mut self) {
        if !self.done {
            // Windows deletes it once the handle, dropped right after this, is closed
            let _ = std::fs::remove_file(&self.part);
        }
    }
}

/// All of a file or an error. A phone may end a file early, and that looks like its end.
pub(crate) async fn copy(a: &mut Afc, path: &str, to: &Path) -> Res<(PathBuf, u64)> {
    let before = match a.stat(path).await? {
        Some(s) if s.dir => return Err(bad("That is a folder. Copy the files in it.").into()),
        Some(s) => s,
        None => return Err(bad("There is no such file on the iPhone.").into()),
    };
    let mut out = NewFile::create(to, path.rsplit('/').next().unwrap_or(""))?;
    let n = a.read(path, |b| out.f.write_all(b).map_err(|e| local("write the file", e))).await?;
    let after = a.stat(path).await?;
    if after.as_ref().is_none_or(|s| (s.size, s.modified) != (before.size, before.modified)) {
        return Err(error(Code::DeviceError, "The file changed on the iPhone while it was copied, so there is no copy.").into());
    }
    if n != before.size {
        // worth another try: a dropped connection looks like this too
        return Err(Fail::Lost(error(Code::DeviceError, format!("Only {n} of the file's {} bytes arrived, so there is no copy.", before.size))));
    }
    Ok((out.keep(before.modified)?, n))
}

fn free_bytes(dir: &Path) -> Option<u64> {
    use windows::core::HSTRING;
    let mut free = 0;
    // SAFETY: the path and the number outlive the call.
    unsafe { windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(&HSTRING::from(dir), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

/// Copied before: same size, and the date we give a copy.
fn is_same(to: &Path, s: &Stat) -> bool {
    let Ok(m) = std::fs::metadata(to) else { return false };
    let date = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64);
    m.is_file() && m.len() == s.size && date.is_some() && date == s.modified.map(|n| n.div_euclid(1_000_000_000))
}

/// `3 files, 11.2 MB, from 2026-12-24 to 2026-12-26`
fn summary(files: &[(String, Stat)]) -> String {
    let bytes: u64 = files.iter().map(|f| f.1.size).sum();
    let days: Vec<String> = files.iter().filter_map(|f| f.1.made.or(f.1.modified)).map(|n| stamp(n)[..10].to_owned()).collect();
    let when = match (days.iter().min(), days.iter().max()) {
        (Some(a), Some(b)) if a == b => format!(", of {a}"),
        (Some(a), Some(b)) => format!(", from {a} to {b}"),
        _ => String::new(),
    };
    format!("{} file{}, {:.1} MB{when}", files.len(), if files.len() == 1 { "" } else { "s" }, bytes as f64 / 1e6)
}

/// Nothing after this has a chance either.
fn ends_all(e: &Error) -> bool {
    matches!(e.code, Code::NoPhone | Code::PhoneNotReady | Code::NotTrusted | Code::PhoneLocked)
}

impl Phone {
    fn root(&self, ask: &FileAsk) -> Result<(String, bool)> {
        let photos = is_photo_path(ask.app.as_deref(), &ask.path);
        // the folder itself holds nothing but folders with names
        Ok((app_path(ask.app.as_deref(), &ask.path)?, photos && device_path(&ask.path)? != "/"))
    }

    pub(crate) async fn find_files(&self, ask: &FileAsk) -> Result<Listing> {
        let (path, photos) = self.root(ask)?;
        let all = self.link.again(async || gather(&mut self.files(ask.app.as_deref()).await?, &path, photos).await).await?;
        Ok(listing(all, ask, photos))
    }

    pub(crate) async fn copy_files(&self, ask: &FileAsk, to: &Path, how: &PullHow, stop: &dyn Fn() -> bool) -> Result<Pulled> {
        // any file in it
        let inside = winbase::place::may_write(&to.join("a")).map_err(|e| place("create the folder", e))?;
        let to = inside.parent().unwrap_or(&inside);
        if to.is_file() {
            return Err(bad("Several files need a folder on this PC, and that is a file."));
        }
        if !narrowed(ask) {
            return Err(bad("Say which files: `newest`, `match`, `since` or their names."));
        }
        let (path, photos) = self.root(ask)?;
        let app = ask.app.as_deref();
        let all = self.link.again(async || gather(&mut self.files(app).await?, &path, photos).await).await?;
        let files: Vec<(String, Stat)> = select(all, ask, photos).into_iter().filter(|i| !i.dir).flat_map(|i| i.parts).collect();
        if files.is_empty() {
            return Err(bad("No file on the iPhone fits that."));
        }
        let lacking = ask.names.iter().find(|n| !files.iter().any(|f| f.0 == **n));
        if let Some(n) = lacking {
            return Err(bad(format!("There is no file {n} there.")));
        }
        let bytes: u64 = files.iter().map(|f| f.1.size).sum();
        let what = summary(&files);
        let most = how.max_bytes.unwrap_or(BYTES_MOST);
        if files.len() > COPIED_MOST || bytes > most {
            return Err(bad(format!("That is {what}. At most {COPIED_MOST} files and {:.0} MB go at once: narrow it down.", most as f64 / 1e6)));
        }
        if photos && !how.confirm {
            return Err(error(Code::NotPermitted, format!("These are the user's photos: {what}. Ask the user, then call again with `confirm: true`.")));
        }
        std::fs::create_dir_all(to).map_err(|e| local("create the folder", e))?;
        if free_bytes(to).is_some_and(|f| f < bytes + (50 << 20)) {
            return Err(bad(format!("There is not enough room on this PC for {what}.")));
        }

        let mut out = Pulled::default();
        let (mut next, mut tries) = (0, 0);
        let r = self
            .link
            .again(async || {
                let mut a = self.files(app).await?;
                while let Some((name, s)) = files.get(next).filter(|_| !stop()) {
                    let dest = to.join(windows_name(name.rsplit('/').next().unwrap_or(name)));
                    if is_same(&dest, s) {
                        out.same.push(name.clone());
                    } else {
                        tries += 1;
                        match copy(&mut a, &format!("{}/{name}", path.trim_end_matches('/')), &dest).await {
                            Ok((to, bytes)) => {
                                out.bytes += bytes;
                                out.saved.push(Saved { name: name.clone(), to, bytes });
                            }
                            // from its beginning, on a new connection
                            Err(Fail::Lost(e)) if tries < TRIES => return Err(Fail::Lost(e)),
                            Err(e) => {
                                let again = matches!(e, Fail::Lost(_));
                                out.failed.push((name.clone(), e.error()));
                                if again {
                                    (next, tries) = (next + 1, 0);
                                    return Err(Fail::Lost(error(Code::DeviceError, "The connection to the iPhone dropped.")));
                                }
                            }
                        }
                    }
                    (next, tries) = (next + 1, 0);
                }
                Ok(())
            })
            .await;
        out.not_done = files[next.min(files.len())..].iter().map(|f| f.0.clone()).collect();
        match r {
            Err(e) if out.saved.is_empty() && out.same.is_empty() && out.failed.is_empty() && ends_all(&e) => return Err(e),
            Err(e) => out.ended = Some(e),
            Ok(()) if !out.not_done.is_empty() => out.ended = Some(error(Code::Cancelled, "The copying was stopped.")),
            Ok(()) => {}
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(name: &str, size: u64, made: i64) -> (String, Stat) {
        (name.into(), Stat { file: true, size, modified: Some(1), made: Some(made * 1_000_000_000), ..Stat::default() })
    }

    #[test]
    fn patterns() {
        for (p, n, want) in [("*", "", true), ("*.heic", "IMG_1.HEIC", true), ("img_00?2.*", "IMG_0012.MOV", true), ("img_00?2.*", "IMG_012.MOV", false), ("a*b*c", "axxbyybzc", true), ("a*b*c", "axxbyybz", false), ("", "x", false), ("**?", "", false), ("[a]", "a", false)] {
            assert_eq!(fits(p, n), want, "{p} {n}");
        }
        // no pattern takes forever
        assert!(!fits(&"*a".repeat(40), &"a".repeat(39)));
    }

    #[test]
    fn photo_folder() {
        for p in ["DCIM", "/dcim/100APPLE", "\\DCIM", "./DCIM/x", "/PhotoData/x", "/", ""] {
            assert!(is_photo_path(None, p), "{p}");
        }
        assert!(!is_photo_path(None, "/Books") && !is_photo_path(Some("a.b"), "/DCIM"));
    }

    #[test]
    fn a_picture_is_one_item_and_the_newest_comes_first() {
        let all = vec![f("100APPLE/IMG_0012.HEIC", 10, 50), f("100APPLE/IMG_0012.MOV", 20, 50), f("100APPLE/IMG_E0012.HEIC", 5, 90), f("100APPLE/IMG_0012.AAE", 1, 90), f("101APPLE/IMG_0012.JPG", 7, 60), f("101APPLE/IMG_EX.PNG", 7, 40)];
        let ask = FileAsk { newest: Some(2), ..FileAsk::default() };
        let l = listing(all.clone(), &ask, true);
        assert_eq!((l.files, l.bytes, l.found, l.counts_only), (6, 50, 2, false));
        assert_eq!(l.items.iter().map(|i| (&*i.name, i.size, i.parts.len())).collect::<Vec<_>>(), [("101APPLE/IMG_0012.JPG", 7, 0), ("100APPLE/IMG_0012.HEIC", 36, 4)]);
        assert_eq!((&*l.kinds[0].ext, l.kinds[0].count), ("HEIC", 2));
        // counted, not named
        let l = listing(all.clone(), &FileAsk::default(), true);
        assert!(l.counts_only && l.items.is_empty() && l.files == 6);
        let l = listing(all.clone(), &FileAsk { since: Some(55), ..FileAsk::default() }, false);
        assert_eq!(l.items.iter().map(|i| &*i.name).collect::<Vec<_>>(), ["100APPLE/IMG_E0012.HEIC", "100APPLE/IMG_0012.AAE", "101APPLE/IMG_0012.JPG"]);
        let l = listing(all, &FileAsk { matching: Some("*.mov".into()), limit: Some(1), ..FileAsk::default() }, false);
        assert_eq!((l.found, l.items.len()), (1, 1));
    }

    #[test]
    fn a_name_is_only_given_to_a_whole_file() {
        let d = std::env::temp_dir().join(format!("iphone-mcp-files-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&d).unwrap();
        let names = || std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
        let mut n = NewFile::create(&d, "a:b.txt").unwrap();
        n.f.write_all(b"half").unwrap();
        assert!(names()[0].ends_with(".part") && !d.join("a_b.txt").exists());
        drop(n);
        assert!(names().is_empty());
        let mut n = NewFile::create(&d, "a.txt").unwrap();
        n.f.write_all(b"new").unwrap();
        // somebody else was faster
        std::fs::write(d.join("a.txt"), "theirs").unwrap();
        assert!(n.keep(None).is_err());
        assert_eq!((names(), std::fs::read(d.join("a.txt")).unwrap()), (vec!["a.txt".to_string()], b"theirs".to_vec()));
        assert!(NewFile::create(&d.join("a.txt"), "").is_err());
        let mut n = NewFile::create(&d.join("b.txt"), "").unwrap();
        n.f.write_all(b"xyz").unwrap();
        n.keep(Some(1_700_000_000_500_000_000)).unwrap();
        let s = Stat { file: true, size: 3, modified: Some(1_700_000_000_500_000_000), ..Stat::default() };
        assert!(is_same(&d.join("b.txt"), &s) && !is_same(&d.join("b.txt"), &Stat { size: 4, ..s }));
        assert!(free_bytes(&d).unwrap() > 0);
        std::fs::remove_dir_all(&d).unwrap();
    }

    fn temp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("iphone-mcp-files-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&d).unwrap();
        // by its real name: Windows can give the temp folder by a short name, which is shorter than the one a copy tells
        let real = d.canonicalize().unwrap();
        real.to_str().unwrap().strip_prefix(r"\\?\").map_or(real.clone(), PathBuf::from)
    }

    /// A file in `d` whose full path has `len` characters.
    fn long_target(d: &Path, len: usize) -> PathBuf {
        let dir = d.join("f".repeat(20));
        std::fs::create_dir_all(&dir).unwrap();
        let name = len - dir.as_os_str().len() - 1;
        let to = dir.join(format!("{}.txt", "n".repeat(name - 4)));
        assert_eq!(to.as_os_str().len(), len);
        to
    }

    /// A file with a short name in a folder whose path has `len` characters.
    fn in_long_folder(d: &Path, len: usize) -> PathBuf {
        let (mut dir, mut left) = (d.to_owned(), len - d.as_os_str().len() - 1);
        while left > 101 {
            dir.push("g".repeat(100));
            left -= 101;
        }
        dir.push("g".repeat(left));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(dir.as_os_str().len(), len);
        dir.join("a.txt")
    }

    fn copied(to: &Path) -> PathBuf {
        let mut n = NewFile::create(to, "").unwrap();
        n.f.write_all(b"all of it").unwrap();
        let kept = n.keep(None).unwrap();
        assert_eq!(std::fs::read(to).unwrap(), b"all of it");
        assert_eq!(std::fs::read_dir(kept.parent().unwrap()).unwrap().filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|x| x == "part")).count(), 0);
        std::fs::remove_file(to).unwrap();
        kept
    }

    /// Windows' limits are at 248 for a folder and 260 for a file, and a copy on its way has 14 characters more.
    #[test]
    fn a_long_path_gets_the_whole_file() {
        let d = temp();
        let files = (230..=265).chain([300]).map(|len| long_target(&d, len));
        let folders = (225..=265).chain([300, 500]).map(|len| in_long_folder(&d, len));
        for to in files.chain(folders) {
            // the path as anybody writes it, and nothing cut off
            assert_eq!(copied(&to), to);
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A short name is another way to write a folder. Not every drive has such names.
    #[test]
    fn a_folder_given_by_its_short_name_is_told_by_its_real_one() {
        let d = temp();
        let mut b = [0u16; 1024];
        // SAFETY: the string outlives the call, which writes at most b.len() units.
        let n = unsafe { windows::Win32::Storage::FileSystem::GetShortPathNameW(&windows::core::HSTRING::from(d.as_path()), Some(&mut b)) } as usize;
        let short = PathBuf::from(String::from_utf16_lossy(&b[..n]));
        if n == 0 || short == d {
            println!("NOT TRIED: this drive has no short names");
        } else {
            assert_eq!(copied(&short.join("a.txt")), d.join("a.txt"));
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_long_path_is_never_replaced() {
        let d = temp();
        let to = long_target(&d, 300);
        let mut n = NewFile::create(&to, "").unwrap();
        n.f.write_all(b"new").unwrap();
        std::fs::write(&to, "theirs").unwrap();
        let e = n.keep(None).unwrap_err();
        assert!(e.detail.contains("already exists"), "{}", e.detail);
        assert!(NewFile::create(&to, "").is_err());
        assert_eq!(std::fs::read(&to).unwrap(), b"theirs");
        assert_eq!(std::fs::read_dir(to.parent().unwrap()).unwrap().count(), 1);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_name_too_long_is_said_at_once() {
        let d = temp();
        // itself allowed, but not with what a copy on its way has behind it
        let e = NewFile::create(&d.join("n".repeat(250)), "").err().unwrap();
        assert!(e.detail.contains("name is too long"), "{}", e.detail);
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn prefixes() {
        for (p, want) in [(r"C:\a\b", r"\\?\C:\a\b"), (r"\\server\share\a", r"\\?\UNC\server\share\a"), (r"\\?\C:\a", r"\\?\C:\a")] {
            assert_eq!(verbatim(Path::new(p)).to_string_lossy(), want);
        }
    }

    const HOLD: &str = "PART_FILE_TEST_FOLDER";

    /// Not a test: the process that is killed while its copy is on the way.
    #[test]
    #[ignore = "started by a_part_file_goes_with_its_process"]
    fn hold_a_part_file() {
        let Ok(d) = std::env::var(HOLD) else { return };
        let d = PathBuf::from(d);
        let mut n = NewFile::create(&d.join("copy"), "").unwrap();
        n.f.write_all(b"half").unwrap();
        std::fs::write(d.join("ready"), "").unwrap();
        std::thread::sleep(Duration::from_secs(60));
    }

    #[test]
    fn a_part_file_goes_with_its_process() {
        let d = temp();
        let parts = || std::fs::read_dir(&d).unwrap().filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|x| x == "part")).count();
        let mut c = std::process::Command::new(std::env::current_exe().unwrap())
            .env(HOLD, &d)
            .args(["--exact", "files::tests::hold_a_part_file", "--ignored"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let wait = |done: &dyn Fn() -> bool| (0..1000).any(|_| done() || { std::thread::sleep(Duration::from_millis(10)); false });
        let ready = wait(&|| d.join("ready").exists());
        let held = parts();
        c.kill().unwrap();
        c.wait().unwrap();
        assert!(ready && held == 1, "{ready} {held}");
        assert!(wait(&|| parts() == 0), "the part file stayed");
        // and a copy that is finished stays, whole
        let mut n = NewFile::create(&d.join("copy"), "").unwrap();
        n.f.write_all(b"whole").unwrap();
        n.keep(None).unwrap();
        assert_eq!(std::fs::read(d.join("copy")).unwrap(), b"whole");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
