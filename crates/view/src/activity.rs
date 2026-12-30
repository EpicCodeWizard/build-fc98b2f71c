//! One short line for each action. Whoever writes one only puts it into a queue: a slow or full disk costs lines, never time.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Seek, SeekFrom, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use proto::Activity;

use crate::lock;

/// One file, and the one before it: twice this at most.
const MOST: u64 = 512 << 10;
/// Kept in memory, for whoever starts to look.
const RING: usize = 200;
const QUEUE: usize = 1024;
/// Told to somebody who starts to watch.
const FIRST: usize = 20;
const LONGEST: usize = 120;

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

#[derive(Default)]
struct Ring {
    lines: VecDeque<Activity>,
    /// How many there have been: the number after the last one.
    next: u64,
    watchers: Vec<SyncSender<Activity>>,
}

pub struct Log {
    ring: Arc<Mutex<Ring>>,
    queue: SyncSender<Activity>,
    lost: AtomicU64,
}

impl Log {
    /// `file` None: in memory only.
    pub fn open(file: Option<PathBuf>) -> Arc<Log> {
        let (queue, rx) = sync_channel::<Activity>(QUEUE);
        let ring = Arc::new(Mutex::new(Ring::default()));
        let r = Arc::downgrade(&ring);
        let _ = std::thread::Builder::new().name("activity".into()).spawn(move || keep(&rx, &r, file.map(|f| Disk::new(f, MOST))));
        Arc::new(Log { ring, queue, lost: AtomicU64::new(0) })
    }

    /// Never waits.
    pub fn add(&self, mut a: Activity) {
        for t in [&mut a.client, &mut a.phone, &mut a.action, &mut a.target, &mut a.result] {
            *t = tidy(t);
        }
        if self.queue.try_send(a).is_err() {
            self.lost.fetch_add(1, Relaxed);
        }
    }

    /// Lines that found no room.
    pub fn lost(&self) -> u64 {
        self.lost.load(Relaxed)
    }

    /// The lines from number `from` on, as far as they are still kept, and the number to ask for next.
    pub fn since(&self, from: u64) -> (Vec<Activity>, u64) {
        let r = lock(&self.ring);
        let first = r.next - r.lines.len() as u64;
        (r.lines.iter().skip(from.saturating_sub(first) as usize).cloned().collect(), r.next)
    }

    /// The last few lines, then each new one. One who doesn't keep up is left behind: his channel closes.
    pub fn watch(&self) -> Receiver<Activity> {
        let (tx, rx) = sync_channel(QUEUE);
        let mut r = lock(&self.ring);
        r.lines.iter().rev().take(FIRST).rev().for_each(|a| drop(tx.try_send(a.clone())));
        r.watchers.push(tx);
        rx
    }
}

/// One line each, and nothing that moves a terminal's cursor or turns text around.
fn tidy(t: &str) -> String {
    let odd = |c: char| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}');
    let mut all = t.chars().filter(|c| !odd(*c));
    let mut s: String = all.by_ref().take(LONGEST).collect();
    if all.next().is_some() {
        s.pop();
        s.push('\u{2026}');
    }
    s
}

fn keep(rx: &Receiver<Activity>, ring: &Weak<Mutex<Ring>>, mut disk: Option<Disk>) {
    while let Ok(a) = rx.recv() {
        let Some(ring) = ring.upgrade() else { return };
        {
            let mut r = lock(&ring);
            if r.lines.len() == RING {
                r.lines.pop_front();
            }
            r.lines.push_back(a.clone());
            r.next += 1;
            r.watchers.retain(|w| w.try_send(a.clone()).is_ok());
        }
        if let Some(d) = &mut disk {
            d.write(&a);
        }
    }
}

struct Disk {
    file: PathBuf,
    most: u64,
    open: Option<(File, u64)>,
    told: bool,
}

pub fn older(file: &Path) -> PathBuf {
    file.with_extension("old.jsonl")
}

impl Disk {
    fn new(file: PathBuf, most: u64) -> Disk {
        Disk { file, most, open: None, told: false }
    }

    fn write(&mut self, a: &Activity) {
        if let Err(e) = self.try_write(a) {
            self.open = None;
            if !std::mem::replace(&mut self.told, true) {
                tracing::warn!("the activity log can't be written: {e}");
            }
        }
    }

    fn try_write(&mut self, a: &Activity) -> std::io::Result<()> {
        let mut line = serde_json::to_vec(a)?;
        line.push(b'\n');
        if self.open.as_ref().is_some_and(|o| o.1 + line.len() as u64 > self.most) {
            self.open = None;
        }
        if self.open.is_none() {
            if std::fs::metadata(&self.file).is_ok_and(|m| m.len() + line.len() as u64 > self.most) {
                std::fs::rename(&self.file, older(&self.file))?;
            }
            if let Some(d) = self.file.parent() {
                std::fs::create_dir_all(d)?;
            }
            private(&self.file)?;
            // readers and a cleaner may have it open as well
            let f = OpenOptions::new().append(true).share_mode(7).open(&self.file)?;
            let n = f.metadata()?.len();
            self.open = Some((f, n));
        }
        if let Some((f, n)) = &mut self.open {
            f.write_all(&line)?;
            *n += line.len() as u64;
        }
        Ok(())
    }
}

/// Makes the file if it is missing, for this Windows user alone.
fn private(file: &Path) -> std::io::Result<()> {
    use windows::Win32::Foundation::{ERROR_FILE_EXISTS, GENERIC_WRITE};
    use windows::Win32::Storage::FileSystem::{CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ};
    use windows::core::PCWSTR;
    if file.exists() {
        return Ok(());
    }
    let other = std::io::Error::other;
    let me = pipe::win::user_sid().map_err(other)?;
    let only_me = pipe::win::Security::from_sddl(&format!("D:P(A;;FA;;;{me})")).map_err(other)?;
    let name = pipe::win::wide(&file.to_string_lossy());
    let sa = only_me.attributes();
    // SAFETY: a terminated name, and attributes that outlive the call; the handle is owned at once.
    match unsafe { CreateFileW(PCWSTR(name.as_ptr()), GENERIC_WRITE.0, FILE_SHARE_READ, Some(&sa), CREATE_NEW, FILE_ATTRIBUTE_NORMAL, None) } {
        Ok(h) => {
            drop(pipe::win::Owned(h));
            Ok(())
        }
        Err(e) if e.code() == ERROR_FILE_EXISTS.to_hresult() => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Where the log of this copy lies. A test copy keeps none.
pub fn file() -> Option<PathBuf> {
    if winbase::instance::active() {
        return None;
    }
    Some(winbase::setup::sys::local_app_data()?.join("iphone-mcp").join("logs").join("activity.jsonl"))
}

fn lines_of(f: File) -> impl Iterator<Item = Activity> {
    BufReader::new(f).lines().map_while(|l| l.ok()).filter_map(|l| serde_json::from_str(&l).ok())
}

/// Everything there is from `since` on, the oldest first.
pub fn read(file: &Path, since: u64) -> Vec<Activity> {
    [older(file), file.into()].iter().filter_map(|p| File::open(p).ok()).flat_map(lines_of).filter(|a| a.at >= since).collect()
}

/// Reads what is added to the log from now on, across files.
pub struct Follow {
    file: PathBuf,
    open: Option<File>,
    at: u64,
    half: String,
}

impl Follow {
    pub fn new(file: &Path) -> Follow {
        let at = std::fs::metadata(file).map_or(0, |m| m.len());
        Follow { file: file.into(), open: File::open(file).ok(), at, half: String::new() }
    }

    pub fn more(&mut self) -> Vec<Activity> {
        let mut out = Vec::new();
        self.rest(&mut out);
        // the file has begun anew: the open one is read to its end first
        let len = std::fs::metadata(&self.file).map_or(0, |m| m.len());
        if self.open.is_none() || len < self.at {
            self.open = File::open(&self.file).ok();
            self.at = 0;
            self.half.clear();
            self.rest(&mut out);
        }
        out
    }

    fn rest(&mut self, out: &mut Vec<Activity>) {
        let Some(f) = &mut self.open else { return };
        if f.seek(SeekFrom::Start(self.at)).is_err() {
            return;
        }
        let mut r = BufReader::new(f);
        let mut l = Vec::new();
        while let Ok(n) = r.read_until(b'\n', &mut l) {
            if n == 0 {
                return;
            }
            self.at += n as u64;
            self.half.push_str(&String::from_utf8_lossy(&l));
            l.clear();
            if self.half.ends_with('\n') {
                out.extend(serde_json::from_str(&self.half).ok());
                self.half.clear();
            }
        }
    }
}

fn local(at: u64) -> chrono::DateTime<chrono::Local> {
    chrono::DateTime::from_timestamp_millis(at as i64).unwrap_or_default().with_timezone(&chrono::Local)
}

/// For a terminal.
pub fn line(a: &Activity) -> String {
    let what = if a.target.is_empty() { a.action.clone() } else { format!("{} {}", a.action, a.target) };
    let took = if a.ms < 10_000 { format!("{:.1} s", a.ms as f64 / 1000.0) } else { format!("{} s", a.ms / 1000) };
    format!("{}  {:<44} {:<28} {:>7}  {}", local(a.at).format("%d %b %H:%M:%S"), tidy(&what), tidy(&a.result), took, tidy(&if a.phone.is_empty() { a.client.clone() } else { format!("{}, on {}", a.client, a.phone) }))
}

/// `30s`, `10m`, `2h` and `3d` ago, `14:05` today, or a day such as `2026-12-29`.
pub fn parse_since(s: &str, now: u64) -> Option<u64> {
    let s = s.trim();
    let unit = |c| Some(match c {
        's' => 1,
        'm' => 60,
        'h' => 3600,
        'd' => 86_400,
        _ => return None,
    });
    if let Some(u) = s.chars().last().and_then(unit) {
        let n: u64 = s[..s.len() - 1].parse().ok()?;
        return Some(now.saturating_sub(Duration::from_secs(n.checked_mul(u)?).as_millis() as u64));
    }
    let day = |d: chrono::NaiveDateTime| d.and_local_timezone(chrono::Local).earliest().map(|t| t.timestamp_millis().max(0) as u64);
    if let Ok(t) = chrono::NaiveTime::parse_from_str(s, "%H:%M") {
        return day(local(now).date_naive().and_time(t));
    }
    day(chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()?.and_hms_opt(0, 0, 0)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);

    impl Dir {
        fn new() -> Dir {
            let d = std::env::temp_dir().join(format!("iphone-mcp-activity-{}", pipe::win::random_token()));
            std::fs::create_dir_all(&d).unwrap();
            Dir(d)
        }
        fn file(&self) -> PathBuf {
            self.0.join("logs").join("activity.jsonl")
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn a(n: u64) -> Activity {
        Activity { at: n, client: "test".into(), phone: String::new(), action: "tap".into(), target: format!("'{n}'"), result: "done".into(), ms: 5 }
    }

    fn wait(f: impl Fn() -> bool) {
        let end = std::time::Instant::now() + Duration::from_secs(20);
        while !f() {
            assert!(std::time::Instant::now() < end);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn lines_arrive_in_memory_on_disk_and_at_watchers() {
        let d = Dir::new();
        let l = Log::open(Some(d.file()));
        (0..30).for_each(|n| l.add(a(n)));
        wait(|| l.since(0).1 == 30);
        let w = l.watch();
        l.add(a(30));
        let got: Vec<u64> = (0..21).map(|_| w.recv_timeout(Duration::from_secs(20)).unwrap().at).collect();
        assert_eq!(got, (10..31).collect::<Vec<_>>());
        assert_eq!(l.since(29).0.iter().map(|a| a.at).collect::<Vec<_>>(), [29, 30]);
        assert_eq!(l.since(31), (vec![], 31));
        wait(|| read(&d.file(), 0).len() == 31);
        assert_eq!(read(&d.file(), 28).len(), 3);
        assert_eq!(l.lost(), 0);
    }

    #[test]
    fn only_this_user_may_read_it() {
        use std::process::Command;
        let d = Dir::new();
        let mut k = Disk::new(d.file(), MOST);
        k.write(&a(1));
        let out = Command::new("icacls").arg(d.file()).output().unwrap();
        let t = String::from_utf8_lossy(&out.stdout).into_owned();
        // one entry, and none that comes from the folder
        assert_eq!(t.matches(":(").count(), 1, "{t}");
        assert!(t.contains(":(F)"), "{t}");
    }

    #[test]
    fn it_stays_small_and_a_reader_that_follows_misses_nothing() {
        let d = Dir::new();
        let mut k = Disk::new(d.file(), 1000);
        let mut f = Follow::new(&d.file());
        let mut seen = Vec::new();
        for n in 0..200 {
            k.write(&a(n));
            seen.extend(f.more().iter().map(|a| a.at));
        }
        assert_eq!(seen, (0..200).collect::<Vec<_>>());
        let sizes = [d.file(), older(&d.file())].map(|p| std::fs::metadata(p).unwrap().len());
        assert!(sizes.iter().all(|s| *s <= 1000), "{sizes:?}");
        assert!(!k.told);
        let kept = read(&d.file(), 0);
        assert!(kept.len() < 40 && kept.last().unwrap().at == 199 && kept.windows(2).all(|w| w[1].at == w[0].at + 1));
    }

    #[test]
    fn a_disk_that_refuses_costs_lines_and_no_time() {
        let d = Dir::new();
        std::fs::create_dir_all(d.file()).unwrap();
        let l = Log::open(Some(d.file()));
        let t = std::time::Instant::now();
        (0..5000).for_each(|n| l.add(a(n)));
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
        wait(|| l.since(0).1 + l.lost() == 5000);
    }

    #[test]
    fn a_line_stays_one_line() {
        let l = Log::open(None);
        l.add(Activity { client: "x\n\u{1b}[2Jy".into(), target: format!("\u{202e}{}", "z".repeat(500)), ..a(1) });
        wait(|| l.since(0).1 == 1);
        let x = l.since(0).0.remove(0);
        assert_eq!((x.client.as_str(), x.target.chars().count()), ("x[2Jy", LONGEST));
        assert!(!line(&x).contains(['\n', '\u{1b}', '\u{202e}']));
    }

    #[test]
    fn since() {
        let now = 1_766_000_000_000;
        assert_eq!(parse_since("10m", now), Some(now - 600_000));
        assert_eq!(parse_since(" 2h ", now), Some(now - 7_200_000));
        assert!(parse_since("00:00", now).is_some_and(|t| t <= now && now - t < 25 * 3_600_000));
        assert!(parse_since("2025-01-01", now).is_some_and(|t| t < now));
        for bad in ["", "m", "-5m", "x", "25:00", "99999999999999999999d", "ä"] {
            assert_eq!(parse_since(bad, now), None, "{bad}");
        }
    }
}
