//! The program `front`: what it prints about the front app, and what it never does.

mod mock;
#[path = "../examples/front.rs"]
#[allow(dead_code)]
mod program;

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mock::UDID;

#[derive(Clone, Default)]
struct Out(Arc<Mutex<Vec<u8>>>);
impl Write for Out {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl Out {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
    fn until(&self, what: &str) {
        let end = Instant::now() + Duration::from_secs(20);
        while !self.text().contains(what) {
            assert!(Instant::now() < end, "{what} in {}", self.text());
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

struct Dir(std::path::PathBuf);
impl Dir {
    fn new() -> Dir {
        let d = std::env::temp_dir().join(format!("iphone-mcp-front-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&d).unwrap();
        Dir(d)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const LONG: Duration = Duration::from_secs(60);
const SPRINGBOARD: &str = "/System/Library/CoreServices/SpringBoard.app/SpringBoard";

#[test]
fn one_word_per_change_and_no_name_of_another_app() {
    let (m, d, out) = (mock::phone(), Dir::new(), Out::default());
    let keys = d.0.join("keys.txt");
    let p = m.mux().phone(UDID);
    std::thread::scope(|s| {
        let t = s.spawn(|| program::watch(&p, &d.0, LONG, Some(&keys), &mut out.clone()));
        out.until("watching");
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis();
        std::fs::write(&keys, format!("{now}\nnonsense\n{}\n", now + 100_000)).unwrap();
        m.front("<SBApplication: 0x1; com.apple.mobilecal>");
        out.until(" calendar");
        m.front("<SBApplication: 0x1; com.secret.bank>");
        out.until(" other");
        m.front("(null)");
        out.until(" none");
        m.front("(null)");
        m.log(58, 0, SPRINGBOARD, "a message from Alice");
        m.front("<private>");
        m.front("<SBApplication: 0x1; com.iphonemcp.inputprobe>");
        out.until(" ours");
        std::fs::write(d.0.join("DROP"), "").unwrap();
        let since = Instant::now();
        t.join().unwrap().unwrap();
        assert!(since.elapsed() < Duration::from_secs(2));
    });
    let text = out.text();
    let changes: Vec<&str> = text.lines().skip(1).take(4).map(|l| l.split_once(' ').unwrap().1).collect();
    assert_eq!(changes, ["calendar", "other", "none", "ours"]);
    for l in ["changes 4", "breaks 0", "unreadable 1", "SpringBoard's lines 7", "repeats, not printed 1", "filtered by the phone", "keys 2", "key 2 -> no change"] {
        assert!(text.lines().any(|x| x == l), "{l} in {text}");
    }
    assert!(text.contains(", stopped") && text.contains("key 1 -> calendar after ") && text.contains(" ms from the phone writing it") && text.contains("times on the way are good to "), "{text}");
    for secret in ["secret", "bank", "Alice", "private", "SBApplication", "com."] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
}

#[test]
fn a_phone_that_does_not_filter_is_named_and_its_lines_are_not() {
    let (m, d, out) = (mock::phone(), Dir::new(), Out::default());
    let p = m.mux().phone(UDID);
    std::thread::scope(|s| {
        let t = s.spawn(|| program::watch(&p, &d.0, LONG, None, &mut out.clone()));
        out.until("watching");
        // even if it looks like the right line
        m.log_unfiltered(77, "/Applications/Chat.app/Chat", "Front display did change: <SBApplication: 0x1; com.apple.mobilecal>");
        m.front("(null)");
        out.until(" none");
        m.drop_all();
        let end = Instant::now() + Duration::from_secs(20);
        while p.front_counts().is_none_or(|c| c.breaks == 0) {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(5));
        }
        std::fs::write(d.0.join("STOP"), "").unwrap();
        t.join().unwrap().unwrap();
    });
    let text = out.text();
    assert!(text.contains("filtered HERE, in memory: the phone sent 1 lines") && text.contains("changes 1\nbreaks 1\n"), "{text}");
    assert!(!text.contains("calendar") && !text.contains("Chat"));
}

#[test]
fn it_ends_in_time_and_never_begins_when_the_phone_is_wanted() {
    let (m, d, out) = (mock::phone(), Dir::new(), Out::default());
    let p = m.mux().phone(UDID);
    let t = Instant::now();
    program::watch(&p, &d.0, Duration::from_millis(300), None, &mut out.clone()).unwrap();
    assert!(t.elapsed() < Duration::from_secs(10) && out.text().contains("filtered not known"));
    for f in ["DROP", "STOP"] {
        let (m, d) = (mock::phone(), Dir::new());
        std::fs::write(d.0.join(f), "").unwrap();
        assert!(program::watch(&m.mux().phone(UDID), &d.0, LONG, None, &mut Out::default()).is_err());
        assert!(m.asked.lock().unwrap().is_empty());
    }
}
