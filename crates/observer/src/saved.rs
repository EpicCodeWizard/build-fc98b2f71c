//! Files that a tool leaves on this PC: where one may go, and how it gets there without ever replacing another.

use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf, Prefix};

use proto::{Code, Error, Result};

const FOLDER: &str = "its folder does not exist";

fn bad(path: &str, why: &str) -> Error {
    Error::new(Code::BadRequest, format!("Can't use {path}: {why}"))
}

/// The path comes from an agent that also reads what the phone shows, so nothing but plain files is taken: no share of
/// another computer, no device, no stream inside a file.
fn on_a_disk(path: &str) -> Result<PathBuf> {
    let p = PathBuf::from(path);
    let mut parts = p.components();
    let full = matches!(parts.next(), Some(Component::Prefix(x)) if matches!(x.kind(), Prefix::Disk(_))) && parts.next() == Some(Component::RootDir);
    if !full {
        return Err(bad(path, "give the full path of a file on this PC, such as C:\\Users\\me\\Pictures\\a.png"));
    }
    if !parts.clone().all(|c| matches!(c, Component::Normal(n) if n.to_str().is_some_and(is_plain))) {
        return Err(bad(path, "it is not the name of a plain file"));
    }
    Ok(p)
}

/// A new file on a disk of this PC, with one of these endings. `path` may be a folder that exists: then the file gets a
/// name with the time.
pub fn place(path: &str, endings: &[&str], now: [i64; 6]) -> Result<PathBuf> {
    // first of all, so that a forbidden place is always told as that
    winbase::place::may_write(Path::new(path)).map_err(crate::services::place)?;
    let p = on_a_disk(path)?;
    if p.is_dir() {
        let [y, mo, d, h, mi, s] = now;
        let name = format!("iphone-{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}");
        let free = (1..100).map(|n| p.join(if n == 1 { format!("{name}.{}", endings[0]) } else { format!("{name}-{n}.{}", endings[0]) })).find(|f| !exists(f));
        return free.ok_or_else(|| bad(path, "the folder has too many files of this second"));
    }
    let ending = p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    if !ending.is_some_and(|e| endings.contains(&e.as_str())) {
        return Err(bad(path, &format!("the name has to end in .{}", endings.join(" or ."))));
    }
    if exists(&p) {
        return Err(taken(&p));
    }
    if !p.parent().is_some_and(Path::is_dir) {
        return Err(bad(path, FOLDER));
    }
    Ok(p)
}

/// The bytes of a file on a disk of this PC. No other kind of file is opened, as with [`place`], and none with secrets: parts
/// of it go to the agent.
pub fn read(path: &str, ending: &str) -> Result<Vec<u8>> {
    const MOST: u64 = 64 << 20;
    let p = on_a_disk(path)?;
    let no = |why: &str| Error::new(Code::BadRequest, format!("Can't read {path}: {why}"));
    if !p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case(ending)) {
        return Err(no(&format!("it has to be a .{ending}")));
    }
    if !p.is_file() {
        return Err(no("there is no such file"));
    }
    let f = winbase::place::open_to_send(&p).map_err(crate::services::place)?;
    let mut v = Vec::new();
    f.take(MOST + 1).read_to_end(&mut v).map_err(|e| no(&e.to_string()))?;
    if v.len() as u64 > MOST { Err(no("it is too large")) } else { Ok(v) }
}

/// Also a link that leads nowhere.
fn exists(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok()
}

fn taken(p: &Path) -> Error {
    bad(&p.display().to_string(), "it exists already, and nothing is replaced. Give another name")
}

/// Windows drops dots and spaces at the end, and takes some names for devices, whatever their ending.
fn is_plain(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let numbered = |s: &str| ["COM", "LPT"].iter().any(|d| s.strip_prefix(d).is_some_and(|n| n.chars().count() == 1 && n.chars().all(|c| c.is_ascii_digit() || "\u{b9}\u{b2}\u{b3}".contains(c))));
    !name.chars().any(|c| c.is_control() || "<>:\"/\\|?*".contains(c)) && !name.ends_with(['.', ' ']) && !["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str()) && !numbered(&stem)
}

/// Taken away unless it got its real name.
struct Part(PathBuf);

impl Drop for Part {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Writes `data` beside `to` first. `may` is asked last, just before the file gets its name: the screen it shows may have
/// been a private one after all.
pub fn write_new(to: &Path, data: &[u8], may: &dyn Fn() -> Result<()>) -> Result<()> {
    // held until the end: nobody can put another folder there meanwhile
    let folder = winbase::place::pin(to).map_err(crate::services::place)?;
    let to = &folder.file;
    let failed = |e: std::io::Error| Error::new(Code::DeviceError, format!("Writing {} failed: {e}. Nothing is left of it", to.display()));
    let mut n = 0;
    let (mut file, part) = loop {
        let mut name = to.file_name().unwrap_or_default().to_owned();
        name.push(format!(".{}-{n}.part", std::process::id()));
        let p = to.with_file_name(name);
        match std::fs::File::create_new(&p) {
            Ok(f) => {
                winbase::place::check_new(&f, &p).map_err(crate::services::place)?;
                break (f, Part(p));
            }
            // left by one that crashed: not ours to delete
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 100 => n += 1,
            Err(e) => return Err(failed(e)),
        }
    };
    file.write_all(data).and_then(|()| file.sync_all()).map_err(failed)?;
    if file.metadata().map_err(failed)?.len() != data.len() as u64 {
        return Err(failed(std::io::ErrorKind::WriteZero.into()));
    }
    drop(file);
    may()?;
    if let Err(e) = rename_new(&part.0, to) {
        return Err(if exists(to) { taken(to) } else { failed(e) });
    }
    Ok(())
}

/// Unlike `std::fs::rename`, which replaces what is there.
fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    use windows::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
    use windows::core::HSTRING;
    // SAFETY: two paths that end in zero
    unsafe { MoveFileExW(&HSTRING::from(from), &HSTRING::from(to), MOVEFILE_WRITE_THROUGH) }.map_err(std::io::Error::from)
}

/// `a.png` as `a-2.png`.
pub fn numbered(to: &Path, n: usize) -> PathBuf {
    let part = |s: Option<&std::ffi::OsStr>| s.unwrap_or_default().to_string_lossy().into_owned();
    to.with_file_name(format!("{}-{n}.{}", part(to.file_stem()), part(to.extension())))
}

/// The one line the agent gets instead of the picture.
pub fn told(to: &Path, w: u32, h: u32, bytes: usize) -> String {
    format!("Saved {}, {w}x{h}, {:.1} MB. It stays there until somebody deletes it", to.display(), bytes as f64 / 1e6)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: [i64; 6] = [2026, 12, 27, 9, 5, 7];
    const PICTURE: [&str; 2] = ["png", "jpg"];

    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Dir {
            let p = std::env::temp_dir().join(format!("iphone-mcp-saved-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&p).unwrap();
            Dir(p)
        }
        fn at(&self, n: &str) -> String {
            self.0.join(n).display().to_string()
        }
        fn files(&self) -> Vec<String> {
            let mut v: Vec<String> = std::fs::read_dir(&self.0).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            v.sort();
            v
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn only_plain_new_files_on_this_pc() {
        let d = Dir::new("place");
        assert_eq!(place(&d.at("a.PNG"), &PICTURE, NOW).unwrap(), d.0.join("a.PNG"));
        assert_eq!(place(&d.at("Bild vom Handy.jpg"), &PICTURE, NOW).unwrap(), d.0.join("Bild vom Handy.jpg"));
        std::fs::write(d.0.join("old.png"), b"x").unwrap();
        assert!(place(&d.at("old.png"), &PICTURE, NOW).unwrap_err().detail.contains("exists already"));
        for n in ["a.txt", "a", "a.png.exe", "a.lnk", "nul.png", "COM1.png", "con .png", "a.png.", "a.png ", "a.png:b.png", "a:b.png", "a*.png", "no\\a.png", "..\\a.png", "a\u{1}.png"] {
            assert!(place(&d.at(n), &PICTURE, NOW).is_err(), "{n}");
        }
        for p in ["a.png", "", "C:a.png", "\\a.png", "\\\\server\\share\\a.png", "\\\\?\\C:\\a.png", "\\\\.\\C:\\a.png", "\\\\.\\pipe\\a.png", "//server/share/a.png", "https://a.b/c.png"] {
            assert!(place(p, &PICTURE, NOW).is_err(), "{p}");
        }
        assert!(!d.0.join("no").exists(), "no folder is made");
    }

    /// What an agent says can come from a web page. The rules are those of `winbase::place`; here, that they are asked.
    #[test]
    fn not_where_programs_find_orders_or_keys_lie() {
        let d = Dir::new("places");
        let refused = |r: Result<()>| r.unwrap_err().code == Code::NotPermitted;
        for n in [".git", ".vscode", ".ssh"] {
            std::fs::create_dir(d.0.join(n)).unwrap();
            let p = d.at(&format!("{n}\\a.png"));
            assert!(refused(place(&p, &PICTURE, NOW).map(drop)), "{n}");
            assert!(refused(write_new(Path::new(&p), b"x", &|| Ok(()))) && std::fs::read_dir(d.0.join(n)).unwrap().next().is_none(), "{n}");
        }
        std::fs::write(d.0.join(".ssh").join("b.png"), b"key").unwrap();
        assert!(refused(read(&d.at(".ssh\\b.png"), "png").map(drop)));
        std::fs::write(d.0.join("c.png"), b"picture").unwrap();
        assert_eq!(read(&d.at("c.png"), "png").unwrap(), b"picture");
    }

    #[test]
    fn a_folder_gets_a_name_with_the_time() {
        let d = Dir::new("folder");
        let a = place(&d.at(""), &PICTURE, NOW).unwrap();
        assert_eq!(a, d.0.join("iphone-20261227-090507.png"));
        std::fs::write(a, b"x").unwrap();
        assert_eq!(place(&d.at(""), &PICTURE, NOW).unwrap(), d.0.join("iphone-20261227-090507-2.png"));
    }

    #[test]
    fn it_is_there_whole_or_not_at_all() {
        let d = Dir::new("write");
        let to = d.0.join("a.png");
        let yes = || Ok(());
        write_new(&to, b"picture", &yes).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"picture");
        // somebody was quicker
        let e = write_new(&to, b"other", &yes).unwrap_err();
        assert!(e.code == Code::BadRequest && e.detail.contains("exists already"), "{e:?}");
        assert_eq!(std::fs::read(&to).unwrap(), b"picture");
        // it had turned private meanwhile
        let no = || Err(Error::new(Code::ProtectedScreen, "private"));
        assert_eq!(write_new(&d.0.join("b.png"), b"secret", &no).unwrap_err().code, Code::ProtectedScreen);
        assert!(write_new(&d.0.join("gone").join("c.png"), b"x", &yes).is_err());
        assert_eq!(d.files(), ["a.png"], "nothing else is left");
        // what a crash left does not stand in the way, and stays
        let left = d.0.join(format!("d.png.{}-0.part", std::process::id()));
        std::fs::write(&left, b"half").unwrap();
        write_new(&d.0.join("d.png"), b"whole", &yes).unwrap();
        assert!(left.exists() && d.files().len() == 3);
    }
}
