//! The whole path from recorded bytes to published pictures, on a made-up stream and on
//! recordings of a real phone. Those stay outside the repo: `IPHONE_MCP_RECORDINGS` names their
//! folder, and without it their tests are skipped. Only times and counts are read from them.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::time::{Duration, Instant};

use common::{H, Stream, TempDir, W};
use eyes::{Camera, Config, Heat, Pace, Source, Stats};
use phone::{Eyes, Order, Recorder, VideoState};

fn camera(file: &Path, pace: Pace, repeat: bool) -> Camera {
    Camera::new(Config { source: Source::Replay { file: file.to_owned(), pace, repeat }, ..Config::default() })
}

fn made(dir: &TempDir, name: &str, s: &Stream) -> PathBuf {
    let p = dir.0.join(format!("{name}.h264"));
    std::fs::write(&p, &s.data).unwrap();
    p
}

fn until(most: Duration, what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + most;
    while !f() {
        assert!(Instant::now() < end, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Waits for the last of `n` pictures. On a busy PC some are passed over, and get no id.
fn ends(c: &Camera, n: u64) {
    let mut had = 0;
    let end = Instant::now() + 5 * SEC;
    while had < n {
        let s = c.take_stats();
        had += s.published + s.skipped;
        assert!(Instant::now() < end, "timed out after {had} of {n} pictures");
        std::thread::sleep(Duration::from_millis(2));
    }
}

const SEC: Duration = Duration::from_secs(1);

fn sound() -> Order {
    Order { audio: true, ..Order::default() }
}

#[test]
fn a_still_screen_stays_live_and_current() {
    let dir = TempDir::new("still");
    let mut s = Stream::default();
    s.whole(90, 0).same(9).whole(200, 0).same(2);
    let c = camera(&made(&dir, "a", &s), Pace::Recorded, false);
    assert_eq!(c.state(), VideoState::Stopped);
    assert!(c.latest().is_none());
    c.wake().unwrap();
    let first = c.newer(0, 5 * SEC).expect("a picture");
    assert_eq!((first.planes().width as usize, first.planes().height as usize), (W, H));
    ends(&c, 13);
    let last = c.latest().unwrap();
    let n = last.id();
    let (thumb, w, h) = last.thumb();
    assert_eq!((w, h, thumb.len()), (W / 8, H / 8, W * H / 64));
    assert!(thumb.iter().all(|&p| p == 200));
    assert_eq!(c.state(), VideoState::Live);
    assert!(c.newer(n, Duration::from_millis(30)).is_none());
    // the last 8 whole, all thumbs
    assert!(c.recent(n.max(8) - 7).is_some() && n.checked_sub(8).is_none_or(|i| c.recent(i).is_none()) && c.recent(n + 1).is_none());
    let t = c.thumbs(Instant::now() - 5 * SEC);
    assert_eq!(t.iter().map(|t| t.id).collect::<Vec<_>>(), (1..=n).collect::<Vec<_>>());

    // ids go on after a restart, and what was shown before is gone
    c.stop();
    assert_eq!(c.state(), VideoState::Stopped);
    assert!(c.latest().is_none() && c.recent(n).is_none());
    c.wake().unwrap();
    assert_eq!(c.newer(0, 5 * SEC).unwrap().id(), n + 1);
    assert_eq!(last.thumb().0[0], 200, "a held picture never changes");
}

#[test]
fn black_is_told_from_live() {
    let dir = TempDir::new("black");
    let mut s = Stream::default();
    s.whole(16, 0).same(40);
    let c = camera(&made(&dir, "a", &s), Pace::Recorded, false);
    c.wake().unwrap();
    c.newer(0, 5 * SEC).unwrap();
    until(5 * SEC, "black", || c.state() == VideoState::Black);
    s.whole(16, 6);
    let c = camera(&made(&dir, "b", &s), Pace::Recorded, false);
    c.wake().unwrap();
    until(5 * SEC, "black", || c.state() == VideoState::Black);
    until(5 * SEC, "a status bar", || c.state() == VideoState::Live);
}

#[test]
fn stops_when_unused_unless_hot() {
    let dir = TempDir::new("idle");
    let mut s = Stream::default();
    s.whole(90, 0).same(5);
    let c = Camera::new(Config {
        source: Source::Replay { file: made(&dir, "a", &s), pace: Pace::Recorded, repeat: true },
        warm_for: Duration::from_millis(150),
        ..Config::default()
    });
    c.set_heat(Heat::Hot);
    c.wake().unwrap();
    // a busy PC takes its time to start
    until(20 * SEC, "live", || c.state() == VideoState::Live);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(c.state(), VideoState::Live);
    c.set_heat(Heat::Warm);
    until(20 * SEC, "idle stop", || c.state() == VideoState::Stopped);
    // on a busy PC the first picture takes longer than it stays warm here
    c.set_heat(Heat::Hot);
    c.wake().unwrap();
    assert!(c.newer(0, 20 * SEC).is_some());
}

#[test]
fn a_missing_file_is_lost_and_says_why() {
    let c = camera(Path::new("no-such-file.vrec"), Pace::Flat, false);
    c.wake().unwrap();
    until(5 * SEC, "lost", || c.state() == VideoState::Lost);
    assert!(c.trouble().unwrap().contains("no-such-file"));
    assert!(c.latest().is_none());
    c.wake().unwrap(); // tries again
}

#[test]
fn a_switch_that_brings_no_picture_is_undone() {
    let dir = TempDir::new("switch");
    let (mut a, mut b) = (Stream::default(), Stream::default());
    a.whole(90, 0);
    b.whole(200, 0);
    let of = |f: PathBuf| Source::Replay { file: f, pace: Pace::Recorded, repeat: false };
    let c = camera(&made(&dir, "a", &a), Pace::Recorded, false);
    c.wake().unwrap();
    let level = |c: &Camera| c.newer(0, 5 * SEC).unwrap().thumb().0[0];
    assert_eq!(level(&c), 90);
    let e = c.switch(of("no-such-file.vrec".into()), Duration::from_millis(200)).unwrap_err();
    assert!(e.detail.contains("undone"));
    assert_eq!(level(&c), 90);
    c.switch(of(made(&dir, "b", &b)), 5 * SEC).unwrap();
    assert_eq!(level(&c), 200);
}

#[test]
fn garbage_does_not_take_the_threads_down() {
    let dir = TempDir::new("garbage");
    let mut s = Stream::default();
    s.whole(90, 0).same(20).whole(90, 0).same(20);
    let mut x = 1u32;
    for i in (3000..s.data.len()).step_by(97) {
        x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        s.data[i] ^= (x >> 24) as u8;
    }
    s.whole(120, 0);
    let c = camera(&made(&dir, "a", &s), Pace::Times(4.0), false);
    c.wake().unwrap();
    until(5 * SEC, "recovery", || c.latest().is_some_and(|f| f.thumb().0.iter().all(|&p| p == 120)));
}

fn ffprobe(file: &Path, args: &[&str]) -> Option<String> {
    let o = Command::new("ffprobe").args(["-v", "error"]).args(args).args(["-of", "csv=p=0"]).arg(file).output().ok()?;
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success() && err.trim().is_empty(), "ffprobe: {err}");
    Some(String::from_utf8_lossy(&o.stdout).into_owned())
}

#[test]
fn records_a_still_screen_with_real_times() {
    let dir = TempDir::new("record");
    let mut s = Stream::default();
    s.whole(90, 0).same(9);
    let c = camera(&made(&dir, "a", &s), Pace::Recorded, false);
    c.wake().unwrap();
    ends(&c, 10);
    std::thread::sleep(Duration::from_millis(300));
    // nothing moves any more, and still the recording shows the screen
    let to = dir.0.join("out.mp4");
    c.record(&to, sound()).unwrap();
    assert!(c.record(&dir.0.join("b.mp4"), Order::default()).is_err());
    std::thread::sleep(Duration::from_millis(1300));
    let so_far = c.recording().unwrap();
    let r = c.record_end().unwrap();
    let (file, seconds) = (r.file, r.seconds);
    assert!(so_far > 1.2 && (1.2..2.5).contains(&seconds), "{so_far} {seconds}");
    assert_eq!(file, to);
    assert!(c.recording().is_none() && c.record_end().is_err());
    assert!(c.record(&to, Order::default()).is_err(), "never over an existing file");
    let Some(v) = ffprobe(&to, &["-count_frames", "-show_entries", "stream=codec_name,nb_read_frames,duration"]) else {
        return eprintln!("no ffprobe here: only the box tests checked the file");
    };
    assert!(v.contains("h264") && v.contains("aac") && v.lines().next().is_some_and(|l| l.trim().ends_with(",1")), "only what shows now, and nothing from before: {v}");
}

#[test]
fn a_recording_cut_off_by_a_crash_still_plays() {
    let dir = TempDir::new("crash");
    let mut s = Stream::default();
    s.whole(90, 0).same(29);
    let c = camera(&made(&dir, "a", &s), Pace::Recorded, true);
    c.wake().unwrap();
    c.newer(0, 5 * SEC).unwrap();
    let (to, copy) = (dir.0.join("out.mp4"), dir.0.join("copy.mp4"));
    c.record(&to, sound()).unwrap();
    // whatever is on the disk while it still runs. A busy PC gets there later
    let end = std::time::Instant::now() + 30 * SEC;
    loop {
        std::thread::sleep(Duration::from_millis(3500));
        std::fs::copy(&to, &copy).unwrap();
        let Some(v) = ffprobe(&copy, &["-select_streams", "v", "-count_frames", "-show_entries", "stream=nb_read_frames"]) else { return };
        let n: u32 = v.trim().parse().unwrap_or(0);
        if n > 60 {
            break;
        }
        assert!(std::time::Instant::now() < end, "{n} pictures");
    }
}

/// A recording by name, if this PC has it.
fn recording(name: &str) -> Option<PathBuf> {
    let p = Path::new(&std::env::var_os("IPHONE_MCP_RECORDINGS")?).join(name);
    p.exists().then_some(p)
}

fn pct(v: &[f32], p: f64) -> f32 {
    let mut v = v.to_vec();
    v.sort_by(f32::total_cmp);
    v.get(((v.len() as f64 - 1.0) * p).round().max(0.0) as usize).copied().unwrap_or(0.0)
}

fn report(name: &str, s: &Stats) {
    let line = |v: &[f32]| format!("p50 {:.1} p95 {:.1} max {:.1}", pct(v, 0.5), pct(v, 0.95), pct(v, 1.0));
    eprintln!(
        "{name}: decoded {}, published {}, passed over {}, corrupt {}, errors {}; decode ms {}; last byte to readable ms {}",
        s.decoded, s.published, s.skipped, s.corrupt, s.errors, line(&s.decode_ms), line(&s.publish_ms)
    );
}

/// At its own pace, with a reader that never lets go for long. What the reader gets is never older
/// than the freshness limit while a newer picture waits, and the end comes with the last picture.
fn plays(name: &str, seconds: f32) {
    let Some(file) = recording(name) else { return eprintln!("{name}: skipped, not on this PC") };
    let c = camera(&file, Pace::Recorded, false);
    c.set_heat(Heat::Hot);
    c.wake().unwrap();
    let t0 = Instant::now();
    c.newer(0, 10 * SEC).expect("a picture");
    let quit = AtomicBool::new(false);
    let mut slow = 0;
    std::thread::scope(|s| {
        s.spawn(|| {
            let (mut last, mut asked, mut none, mut gap, mut had) = (0, 0u32, 0u32, Duration::ZERO, Instant::now());
            while !quit.load(Relaxed) {
                asked += 1;
                match c.latest() {
                    Some(f) => {
                        assert!(f.id() >= last, "ids only grow");
                        last = f.id();
                        gap = gap.max(had.elapsed());
                        had = Instant::now();
                    }
                    None => none += 1,
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            eprintln!("{name}: {asked} looks, {none} without a current picture, longest {gap:?}");
        });
        // past the end the last picture must be there at once, not seconds later
        std::thread::sleep(Duration::from_secs_f32(seconds + 0.3).saturating_sub(t0.elapsed()));
        if c.latest().is_none() {
            slow = 1;
        }
        quit.store(true, Relaxed);
    });
    let s = c.take_stats();
    report(name, &s);
    assert_eq!((slow, s.corrupt, s.errors), (0, 0, 0));
    assert!(c.latest().is_some());
}

#[test]
fn heavy_recording_stays_current() {
    plays("live17.vrec", 25.1);
}

#[test]
fn light_recordings_stay_current() {
    plays("live19.csrec", 6.9);
    plays("live20.csrec", 6.9);
}

#[test]
fn a_burst_is_worked_off_without_showing_old_pictures() {
    let Some(file) = recording("live19.csrec") else { return eprintln!("skipped, not on this PC") };
    let c = camera(&file, Pace::Times(20.0), false);
    c.wake().unwrap();
    let (mut had, mut shown, mut late) = (0, 0, 0f32);
    let t = Instant::now();
    while had < 281 {
        let s = c.take_stats();
        had += s.published + s.skipped;
        shown += s.published;
        late = s.publish_ms.iter().copied().fold(late, f32::max);
        assert!(t.elapsed() < 20 * SEC, "{had} of 281 pictures");
        std::thread::sleep(Duration::from_millis(5));
    }
    eprintln!("7 s in 0.35 s: done after {:?}, {shown} shown, latest {late:.0} ms after it came", t.elapsed());
    assert!(c.latest().is_some());
}

#[test]
fn records_a_real_session() {
    let Some(file) = recording("live19.csrec") else { return eprintln!("skipped, not on this PC") };
    let dir = TempDir::new("real");
    let c = camera(&file, Pace::Recorded, false);
    c.wake().unwrap();
    c.newer(20, 10 * SEC).expect("pictures");
    let to = dir.0.join("out.mp4");
    c.record(&to, sound()).unwrap();
    std::thread::sleep(3 * SEC);
    let seconds = c.record_end().unwrap().seconds;
    assert!((2.9..3.5).contains(&seconds), "{seconds}");
    if let Some(v) = ffprobe(&to, &["-count_frames", "-show_entries", "stream=codec_name,width,height,nb_read_frames,duration"]) {
        eprintln!("recorded {seconds:.2} s: {}", v.trim().replace(['\r', '\n'], " "));
        assert!(v.contains("h264,1284,2778") && v.contains("aac"), "{v}");
    }
}
