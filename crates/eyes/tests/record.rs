//! Recordings with private moments, read back picture by picture. The made-up phone shows a grey of its own on each
//! kind of screen, so one private picture in the file would be seen.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::time::{Duration, Instant};

use capture::frame::{FR_IDR, FrameRecord};
use capture::ingest::{FrameSink, IngestSource, Link};
use capture::options::Options;
use capture::qpc::qpc;
use common::{MBS, Stream, TempDir};
use eyes::{Camera, Config, Pace, Source};
use phone::{Curtain, Eyes, LastPrivate, Limits, Order, Private, Recorded, Recorder};

const SEC: Duration = Duration::from_secs(1);
const APP: u8 = 90;
const SPOTLIGHT: u8 = 30;
const HOME: u8 = 200;

/// A part of the video as shown: from, to in seconds, the picture's lowest and highest luma.
type Shown = (f64, f64, u8, u8);

/// Decodes every sample, as a player does.
fn play(file: &Path) -> Vec<Shown> {
    common::video(file).into_iter().map(|p| (p.from, p.to, ends(&p.luma).0, ends(&p.luma).1)).collect()
}

fn camera(dir: &TempDir, s: &Stream, repeat: bool) -> Camera {
    let file = dir.0.join("phone.h264");
    std::fs::write(&file, &s.data).unwrap();
    let c = Camera::new(Config { source: Source::Replay { file, pace: Pace::Recorded, repeat }, ..Config::default() });
    c.wake().unwrap();
    c
}

fn sees(c: &Camera, level: u8) {
    let end = Instant::now() + 20 * SEC;
    let mut id = 0;
    loop {
        assert!(Instant::now() < end, "never saw {level}");
        let Some(f) = c.newer(id, SEC) else { continue };
        if f.thumb().0.iter().all(|&p| p == level) {
            return;
        }
        id = f.id();
    }
}

struct Guard(Arc<Curtain>);

impl Guard {
    fn new() -> Guard {
        Guard(Arc::default())
    }
    fn last(&self) -> Option<LastPrivate> {
        let p = self.0.clone();
        Some(Arc::new(move || p.last()))
    }
    fn private(&self, on: bool) {
        self.0.store(on, SeqCst);
    }
}

fn order(g: &Guard) -> Order {
    Order { private: g.last(), ..Order::default() }
}

/// The app, a while of Spotlight, then Home: each comes in steps, in pictures that build on the ones before.
fn opens_an_app(app: usize, hidden: usize) -> Stream {
    let mut s = Stream::default();
    s.whole(APP, 0).same(app);
    // it slides in over 10 pictures
    (0..10).for_each(|i| {
        s.step(SPOTLIGHT, i * MBS / 10, (i + 1) * MBS / 10);
    });
    s.same(hidden);
    (0..10).for_each(|i| {
        s.step(HOME, i * MBS / 10, (i + 1) * MBS / 10);
    });
    s.same(60);
    s
}

fn has(v: &[Shown], level: u8) -> bool {
    v.iter().any(|s| (s.2..=s.3).contains(&level) && s.2 == s.3)
}

fn clean(v: &[Shown]) {
    // half of a private picture has it as its lowest
    assert!(v.iter().all(|s| s.2 > SPOTLIGHT + 20), "a private picture is in the file: {v:?}");
}

#[test]
fn spotlight_during_a_recording_is_not_in_it_and_the_video_goes_on() {
    let dir = TempDir::new("private");
    let (c, give) = late_phone();
    let mut s = Stream::default();
    give(s.whole(APP, 0), true, qpc());
    sees(&c, APP);
    let (g, to) = (Guard::new(), dir.0.join("a.mp4"));
    c.record(&to, order(&g)).unwrap();
    std::thread::sleep(Duration::from_millis(700));
    g.private(true); // as an action does before it sends anything
    for level in [SPOTLIGHT, HOME] {
        // it slides in over 10 pictures
        for i in 0..10 {
            give(s.step(level, i * MBS / 10, (i + 1) * MBS / 10), false, qpc());
            std::thread::sleep(Duration::from_millis(16));
        }
        sees(&c, level);
        std::thread::sleep(Duration::from_millis(500));
    }
    g.private(false);
    std::thread::sleep(SEC);
    let r = c.record_end().unwrap();
    let v = play(&to);
    clean(&v);
    assert!(has(&v, APP) && has(&v, HOME));
    assert!((r.seconds - v.last().unwrap().1).abs() < 0.01 && r.seconds > 2.0 && r.ended.is_none());
    let [(from, until)] = r.hidden[..] else { panic!("{:?}", r.hidden) };
    // it stands still there, on the app
    assert!(until - from > 1.0 && v.iter().filter(|s| s.0 < until - 0.02 && s.1 > from + 0.02).all(|s| s.2 == APP), "{from} {until} {v:?}");
}

#[test]
fn a_private_screen_known_only_later_is_not_in_it_either() {
    let (mut missed, mut done) = (0, 0);
    while done < 3 {
        let late = [160, 200, 300][done];
        let dir = TempDir::new(&format!("late{late}"));
        let (c, give) = late_phone();
        let mut s = Stream::default();
        give(s.whole(APP, 0), true, qpc());
        sees(&c, APP);
        let (g, to) = (Guard::new(), dir.0.join("a.mp4"));
        c.record(&to, order(&g)).unwrap();
        std::thread::sleep(Duration::from_millis(600));
        // the first piece of it
        give(s.step(SPOTLIGHT, 0, MBS / 10), false, qpc());
        let came = Instant::now();
        for i in 1..10 {
            std::thread::sleep(Duration::from_millis(16));
            give(s.step(SPOTLIGHT, i * MBS / 10, (i + 1) * MBS / 10), false, qpc());
        }
        std::thread::sleep(Duration::from_millis(late).saturating_sub(came.elapsed()));
        g.private(true);
        // what is known after 0.4 s is too late, and a busy PC can be that slow
        if came.elapsed() > Duration::from_millis(400) {
            missed += 1;
            assert!(missed < 20, "this PC is too busy to tell");
            continue;
        }
        give(s.step(HOME, 0, MBS), false, qpc());
        sees(&c, HOME);
        g.private(false);
        std::thread::sleep(Duration::from_millis(700));
        c.record_end().unwrap();
        let v = play(&to);
        clean(&v);
        assert!(has(&v, APP) && has(&v, HOME), "{late}: {v:?}");
        done += 1;
    }
}

#[test]
fn what_was_shown_before_the_start_is_not_in_it() {
    let dir = TempDir::new("before");
    // no whole picture since the private one
    let c = camera(&dir, &opens_an_app(5, 20), false);
    sees(&c, HOME);
    let to = dir.0.join("a.mp4");
    c.record(&to, Order::default()).unwrap();
    std::thread::sleep(Duration::from_millis(600));
    let seconds = c.record_end().unwrap().seconds;
    let v = play(&to);
    assert!(v.iter().all(|s| (s.2, s.3) == (HOME, HOME)) && (seconds - v.last().unwrap().1).abs() < 0.01, "{v:?}");
}

#[test]
fn a_still_screen_is_recorded_again_without_a_new_picture() {
    let dir = TempDir::new("still-again");
    // handed over by the test: a film that runs by itself may be past the app before a busy PC records
    let (c, give) = late_phone();
    let mut s = Stream::default();
    give(s.whole(APP, 0), true, qpc());
    sees(&c, APP);
    let (g, to) = (Guard::new(), dir.0.join("a.mp4"));
    c.record(&to, order(&g)).unwrap();
    std::thread::sleep(Duration::from_millis(700));
    g.private(true);
    give(s.step(HOME, 0, MBS), false, qpc());
    sees(&c, HOME); // the last picture there is
    std::thread::sleep(Duration::from_millis(300));
    g.private(false);
    std::thread::sleep(SEC);
    c.record_end().unwrap();
    let v = play(&to);
    assert!(has(&v, APP) && has(&v, HOME), "{v:?}");
}

#[test]
fn stopped_as_soon_as_it_is_public_it_still_shows_that_screen() {
    let dir = TempDir::new("at-once");
    let mut s = Stream::default();
    s.whole(APP, 0).same(5).step(HOME, 0, MBS);
    let c = camera(&dir, &s, false);
    sees(&c, HOME);
    for i in 0..20 {
        let (g, to) = (Guard::new(), dir.0.join(format!("{i}.mp4")));
        g.private(true);
        c.record(&to, order(&g)).unwrap();
        std::thread::sleep(Duration::from_millis(i * 7));
        g.private(false);
        c.record_end().unwrap();
        assert!(has(&play(&to), HOME));
    }
}

#[test]
fn private_at_the_end_and_all_the_time() {
    let dir = TempDir::new("private-end");
    let (c, give) = late_phone();
    let mut s = Stream::default();
    give(s.whole(APP, 0), true, qpc());
    sees(&c, APP);
    let (g, to) = (Guard::new(), dir.0.join("a.mp4"));
    c.record(&to, order(&g)).unwrap();
    std::thread::sleep(Duration::from_millis(700));
    g.private(true);
    give(s.step(SPOTLIGHT, 0, MBS), false, qpc());
    sees(&c, SPOTLIGHT);
    let r = c.record_end().unwrap();
    let v = play(&to);
    assert!(has(&v, APP) && v.iter().all(|s| s.2 == APP) && r.hidden.len() == 1, "{r:?} {v:?}");
    // nothing may be shown: no file is left
    let none = dir.0.join("b.mp4");
    c.record(&none, order(&g)).unwrap();
    std::thread::sleep(Duration::from_millis(600));
    assert!(c.record_end().is_err() && !none.exists());
}

/// A phone whose pictures are handed over by the test: what they show, and when they came.
struct Late(std::sync::Mutex<std::sync::mpsc::Receiver<(Vec<u8>, bool, u64)>>);

impl IngestSource for Late {
    fn open(&mut self, _: &Options, sink: &mut dyn FrameSink) -> Result<(), String> {
        sink.on_link(Link::Up);
        Ok(())
    }
    fn run(&mut self, stop: &AtomicBool, sink: &mut dyn FrameSink) -> Result<(), String> {
        while !stop.load(SeqCst) {
            let Ok((data, idr, at)) = self.0.lock().unwrap().recv_timeout(Duration::from_millis(5)) else { continue };
            // nothing at all: the cable comes out
            if data.is_empty() {
                return Err("it came out".into());
            }
            sink.on_picture(&data, &mut FrameRecord { t_last_byte: at, flags: if idr { FR_IDR } else { 0 }, ..Default::default() });
        }
        Ok(())
    }
}

fn late_phone() -> (Camera, impl Fn(&mut Stream, bool, u64)) {
    let (tx, rx) = std::sync::mpsc::channel();
    let rx = std::sync::Mutex::new(Some(rx));
    let source = Source::Wireless(eyes::Wireless::new(move || Box::new(Late(std::sync::Mutex::new(rx.lock().unwrap().take().unwrap_or_else(|| std::sync::mpsc::channel().1))))));
    let c = Camera::new(Config { source, ..Config::default() });
    c.wake().unwrap();
    (c, move |s: &mut Stream, idr, at| tx.send((std::mem::take(&mut s.data), idr, at)).unwrap())
}

/// The capture thread may be held up on a busy PC. What came while the screen was private stays out, however late it is
/// handed over.
#[test]
fn pictures_that_are_handed_over_after_the_private_moment_are_not_in_it() {
    for whole in [false, true] {
        let dir = TempDir::new(&format!("held{whole}"));
        let (c, give) = late_phone();
        let mut s = Stream::default();
        give(s.whole(APP, 0), true, qpc());
        sees(&c, APP);
        let (g, to) = (Guard::new(), dir.0.join("a.mp4"));
        c.record(&to, Order { film: 4, ..order(&g) }).unwrap();
        std::thread::sleep(Duration::from_millis(600));
        g.private(true);
        std::thread::sleep(Duration::from_millis(200));
        let came = qpc();
        std::thread::sleep(Duration::from_millis(200));
        g.private(false);
        if whole { give(s.whole(SPOTLIGHT, 0), true, came) } else { give(s.step(SPOTLIGHT, 0, MBS), false, came) }
        sees(&c, SPOTLIGHT);
        // it stays the newest for a while: a still screen
        std::thread::sleep(Duration::from_millis(900));
        give(s.step(HOME, 0, MBS), false, qpc());
        sees(&c, HOME);
        std::thread::sleep(Duration::from_millis(900));
        c.record_end().unwrap();
        let v = play(&to);
        clean(&v);
        assert!(has(&v, APP) && has(&v, HOME), "{v:?}");
    }
}

/// What nobody has found fine yet waits, however long, and is not in the file if nobody ever does.
#[test]
fn what_is_never_found_fine_is_not_in_it() {
    let dir = TempDir::new("sure");
    let (c, give) = late_phone();
    let mut s = Stream::default();
    give(s.whole(APP, 0), true, qpc());
    sees(&c, APP);
    let (g, to, sure) = (Guard::new(), dir.0.join("a.mp4"), Arc::new(std::sync::atomic::AtomicU64::new(qpc())));
    let until = sure.clone();
    c.record(&to, Order { film: 4, sure: Some(Arc::new(move || until.load(SeqCst))), ..order(&g) }).unwrap();
    // longer than everything waits, so the app is written
    std::thread::sleep(Duration::from_millis(700));
    sure.store(qpc(), SeqCst);
    std::thread::sleep(Duration::from_millis(100));
    give(s.step(SPOTLIGHT, 0, MBS), false, qpc());
    std::thread::sleep(Duration::from_millis(1500));
    c.record_end().unwrap();
    let v = play(&to);
    clean(&v);
    assert!(has(&v, APP) && !has(&v, HOME), "{v:?}");
}

/// The darkest and the lightest.
fn ends(luma: &[u8]) -> (u8, u8) {
    (*luma.iter().min().unwrap(), *luma.iter().max().unwrap())
}

/// Every picture shows a pair of greys that no other has, so each one in the file can be asked whether the screen was private
/// when it came. Some are handed over up to 150 ms late. As in the observer, a private time ends when a public picture was seen.
#[test]
fn many_private_moments_make_one_file() {
    let dir = TempDir::new("many");
    let (c, give) = late_phone();
    // the darker half and the lighter half of picture `n`: they take turns in changing
    // the first pair to come again is that of picture 7020
    let greys = |n: usize| (30 + (n / 2 % 90) as u8, 125 + (n.div_ceil(2) % 121) as u8);
    let mut s = Stream::default();
    give(s.whole(greys(0).0, 0), true, qpc());
    give(s.step(greys(0).1, MBS / 2, MBS), false, qpc());
    while c.latest().is_none_or(|f| ends(f.thumb().0) != greys(0)) {
        std::thread::sleep(Duration::from_millis(1));
    }
    let (g, to, stop) = (Guard::new(), dir.0.join("a.mp4"), AtomicBool::new(false));
    // when each picture came, and whether the screen was private then
    let (came, private) = (std::sync::Mutex::new(vec![(qpc(), false)]), AtomicBool::new(false));
    let number = |p: (u8, u8)| (0..came.lock().unwrap().len()).find(|&n| greys(n) == p).expect("a picture nobody sent");
    let mut times = Vec::new();
    std::thread::scope(|t| {
        let shows = t.spawn(|| {
            let mut waiting = Vec::new();
            for n in 1.. {
                if stop.load(SeqCst) {
                    return;
                }
                let mut all = came.lock().unwrap();
                let hidden = private.load(SeqCst);
                let at = qpc();
                all.push((at, hidden));
                drop(all);
                let (dark, light) = greys(n);
                if n % 2 == 0 { s.step(dark, 0, MBS / 2) } else { s.step(light, MBS / 2, MBS) };
                waiting.push((std::mem::take(&mut s.data), at));
                // held up for 9 pictures out of 40, then all at once
                if n % 40 < 31 {
                    for (data, at) in waiting.drain(..) {
                        s.data = data;
                        give(&mut s, false, at);
                    }
                }
                std::thread::sleep(Duration::from_millis(16));
            }
        });
        c.record(&to, order(&g)).unwrap();
        for i in 0..12 {
            std::thread::sleep(Duration::from_millis(550 + i * 13));
            g.private(true);
            private.store(true, SeqCst);
            std::thread::sleep(Duration::from_millis(60 + i * 7));
            private.store(false, SeqCst);
            let first = came.lock().unwrap().len();
            let end = Instant::now() + 10 * SEC;
            while c.latest().is_none_or(|f| number(ends(f.thumb().0)) < first) {
                assert!(Instant::now() < end, "no public picture came");
                std::thread::sleep(Duration::from_millis(1));
            }
            g.private(false);
            times.push(g.0.last().unwrap());
        }
        std::thread::sleep(Duration::from_millis(600));
        let r = c.record_end().unwrap();
        assert!(!r.hidden.is_empty() && r.ended.is_none(), "{r:?}");
        stop.store(true, SeqCst);
        shows.join().unwrap();
    });
    // `play` fails on any picture that builds on a missing one
    let shown: Vec<usize> = play(&to).iter().map(|p| number((p.2, p.3))).collect();
    let came = came.lock().unwrap();
    assert!(came.len() < 7020, "greys came twice");
    let hidden = came.iter().filter(|c| c.1).count();
    println!("{} pictures came, {hidden} of them while the screen was private, in {} times; {} are in the file", came.len(), times.len(), shown.len());
    assert!(came.iter().filter(|c| c.1).all(|c| times.iter().any(|t: &Private| t.from <= c.0 && t.covers(c.0))), "the test is wrong");
    assert_eq!(shown.iter().filter(|n| came[**n].1).count(), 0, "private pictures are in the file");
    // on any PC: between two of the times there is more than half a second
    assert!(hidden > 0 && shown.len() > 20 && shown.is_sorted(), "{shown:?}");
}

fn waits_for_the_end(c: &Camera) -> Recorded {
    let end = Instant::now() + 20 * SEC;
    while c.recording().is_some() {
        assert!(Instant::now() < end, "it did not end by itself");
        std::thread::sleep(Duration::from_millis(5));
    }
    c.record_end().unwrap()
}

#[test]
fn it_ends_by_itself_at_each_limit_with_a_whole_file() {
    let dir = TempDir::new("limits");
    let mut s = Stream::default();
    s.whole(APP, 0).same(30);
    let c = camera(&dir, &s, true);
    sees(&c, APP);
    let to = |n: &str| -> PathBuf { dir.0.join(n) };
    let with = |l: Limits| Order { limits: l, ..Order::default() };
    c.record(&to("a.mp4"), with(Limits { seconds: 1, ..Limits::default() })).unwrap();
    let r = waits_for_the_end(&c);
    assert!((r.seconds - 1.0).abs() < 0.02 && r.ended.as_ref().is_some_and(|e| e.contains("1 s")), "{r:?}");
    assert!((play(&r.file).last().unwrap().1 - r.seconds).abs() < 0.01);

    c.record(&to("b.mp4"), with(Limits { bytes: 300_000, ..Limits::default() })).unwrap();
    let r = waits_for_the_end(&c);
    assert!(r.ended.as_ref().is_some_and(|e| e.contains("limit")) && r.bytes < 420_000 && !play(&r.file).is_empty(), "{r:?}");

    c.record(&to("c.mp4"), with(Limits { free: u64::MAX, ..Limits::default() })).unwrap();
    let r = waits_for_the_end(&c);
    assert!(r.ended.as_ref().is_some_and(|e| e.contains("left on the disk")) && !play(&r.file).is_empty(), "{r:?}");
    // and the next one can start
    c.record(&to("d.mp4"), Order::default()).unwrap();
}

/// The brightness in the middle of each picture of a strip.
fn greys_of(s: &phone::Strip) -> Vec<u8> {
    let (px, w, h) = capture::jpeg::decode(&s.jpeg, capture::color::Rgb::Rgb).unwrap();
    // 8 pixels lie between two of them
    let each = (w as usize + 8) / s.times.len();
    (0..s.times.len()).map(|n| px[(h as usize / 2 * w as usize + n * each + (each - 8) / 2) * 3]).collect()
}

/// How many pictures there are before it depends on the PC. What they show, and where the gap is, doesn't.
#[test]
fn a_strip_leaves_out_the_private_moment() {
    let dir = TempDir::new("strip");
    let (c, give) = late_phone();
    let mut s = Stream::default();
    give(s.whole(APP, 0), true, qpc());
    sees(&c, APP);
    let (g, to) = (Guard::new(), dir.0.join("a.mp4"));
    c.record(&to, Order { film: 4, ..order(&g) }).unwrap();
    std::thread::sleep(Duration::from_millis(600));
    g.private(true);
    for i in 0..10 {
        give(s.step(SPOTLIGHT, i * MBS / 10, (i + 1) * MBS / 10), false, qpc());
        std::thread::sleep(Duration::from_millis(16));
    }
    sees(&c, SPOTLIGHT);
    give(s.step(HOME, 0, MBS), false, qpc());
    sees(&c, HOME);
    g.private(false);
    std::thread::sleep(Duration::from_millis(600));
    let s = c.record_end().unwrap().strip.unwrap();
    let v = greys_of(&s);
    let is = |p: u8, level: u8| p.abs_diff(level) < 4;
    assert!(is(v[0], APP) && is(v[v.len() - 1], HOME) && v.iter().all(|&p| is(p, APP) || is(p, HOME)), "{v:?} at {:?}", s.times);
    // before the first one of Home, and nowhere else
    let home = v.iter().position(|&p| is(p, HOME)).unwrap();
    assert_eq!(s.after_gap, [home], "{v:?} at {:?}", s.times);
    clean(&play(&to));
}

/// As I_PCM stands in the stream: a whole block of one grey.
fn bytes_of(file: &Path, level: u8) -> bool {
    std::fs::read(file).unwrap().windows(200).any(|w| w.iter().all(|&b| b == level))
}

/// The phone was locked, and the news of it comes late: nothing of it is in the file, not even where no player looks.
#[test]
fn a_recording_is_cut_from_before_the_phone_was_locked() {
    for late in [0, 300, 2000, 10_000] {
        let dir = TempDir::new(&format!("cut{late}"));
        let (c, give) = late_phone();
        let mut s = Stream::default();
        give(s.whole(APP, 0), true, qpc());
        sees(&c, APP);
        let to = dir.0.join("a.mp4");
        c.record(&to, Order { film: 4, ..Order::default() }).unwrap();
        for i in 0..100u8 {
            // something of the app that moves
            give(s.step(APP + i % 2 * 20, 0, MBS), false, qpc());
            std::thread::sleep(Duration::from_millis(16));
        }
        let on = qpc();
        let locked = Instant::now();
        // the lock screen, with what comes in on it
        while locked.elapsed() < Duration::from_millis(late) {
            give(s.whole(SPOTLIGHT, 0), true, qpc());
            give(s.step(SPOTLIGHT + 5, 0, MBS), false, qpc());
            std::thread::sleep(Duration::from_millis(40));
        }
        let t = Instant::now();
        let r = c.record_end_before(on).unwrap();
        println!("{late} ms late: closed in {:?}, {:.2} s long", t.elapsed(), r.seconds);
        let v = play(&to);
        assert!(v.len() > 20 && v.iter().all(|p| p.2 >= APP), "{late}: {v:?}");
        // up to that moment
        assert!((r.seconds - v.last().unwrap().1).abs() < 0.01 && r.seconds > 0.9 && r.seconds < 0.1 + 100.0 * 0.1, "{late}: {r:?}");
        assert!(!bytes_of(&to, SPOTLIGHT) && !bytes_of(&to, SPOTLIGHT + 5) && bytes_of(&to, APP), "{late}: its bytes are still in the file");
        assert!(greys_of(r.strip.as_ref().unwrap()).iter().all(|&p| p > SPOTLIGHT + 20), "{late}");
        assert!(r.strip.unwrap().times.iter().all(|t| *t < r.seconds));
        assert!(c.recording().is_none() && c.record_end().is_err(), "nothing goes on by itself");
    }
}

#[test]
fn a_cut_from_before_the_start_or_after_the_end_leaves_no_file() {
    let dir = TempDir::new("cutall");
    let (c, give) = late_phone();
    let mut s = Stream::default();
    let on = qpc();
    give(s.whole(APP, 0), true, qpc());
    sees(&c, APP);
    let to = |n: &str| dir.0.join(n);
    c.record(&to("a.mp4"), Order::default()).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert!(c.record_end_before(on).is_err() && !to("a.mp4").exists());
    // it ends by itself, closed, and only then somebody hears that the phone was locked in the middle of it
    let limits = Limits { seconds: 1, ..Limits::default() };
    c.record(&to("b.mp4"), Order { limits, ..Order::default() }).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let on = qpc();
    let end = Instant::now() + 10 * SEC;
    while c.recording().is_some() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(c.record_end_before(on).is_err() && !to("b.mp4").exists());
    // nothing runs
    assert!(c.record_end_before(on).is_err());
}

fn names(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect()
}

#[test]
fn it_has_its_name_only_when_it_is_whole() {
    let dir = TempDir::new("named");
    let (c, give) = late_phone();
    let mut s = Stream::default();
    give(s.whole(APP, 0), true, qpc());
    sees(&c, APP);
    let to = dir.0.join("a.mp4");
    c.record(&to, Order::default()).unwrap();
    std::thread::sleep(Duration::from_millis(700));
    let during = names(&dir.0);
    let r = c.record_end().unwrap();
    assert!(during.len() == 1 && during[0].ends_with(".part"), "{during:?}");
    assert!(r.file == to && r.bytes == std::fs::metadata(&to).unwrap().len() && names(&dir.0) == ["a.mp4"], "{r:?}");
    clean(&play(&to));
    // cut down to nothing: not even the unfinished one stays
    let on = qpc();
    std::thread::sleep(Duration::from_millis(50));
    c.record(&dir.0.join("b.mp4"), Order::default()).unwrap();
    std::thread::sleep(Duration::from_millis(700));
    assert!(c.record_end_before(on).is_err() && names(&dir.0) == ["a.mp4"], "{:?}", names(&dir.0));
}

#[test]
fn a_file_that_took_the_name_meanwhile_stays() {
    let dir = TempDir::new("taken");
    let (c, give) = late_phone();
    let mut s = Stream::default();
    give(s.whole(APP, 0), true, qpc());
    sees(&c, APP);
    let to = dir.0.join("a.mp4");
    c.record(&to, Order::default()).unwrap();
    std::thread::sleep(Duration::from_millis(700));
    std::fs::write(&to, "mine").unwrap();
    let r = c.record_end().unwrap();
    assert_eq!(std::fs::read(&to).unwrap(), b"mine");
    assert_eq!(r.file.file_name().unwrap(), "a-2.mp4");
    clean(&play(&r.file));
}

/// The test starts itself anew, and ends that program in the middle of a recording.
#[test]
fn a_crash_leaves_no_recording() {
    use std::io::BufRead;
    use std::process::{Command, Stdio};
    const TOLD: &str = "it records now";
    if let Some(d) = std::env::var_os("CRASHES_IN") {
        let (c, give) = late_phone();
        let mut s = Stream::default();
        give(s.whole(APP, 0), true, qpc());
        sees(&c, APP);
        c.record(&PathBuf::from(d).join("a.mp4"), Order::default()).unwrap();
        // some of it is on the disk by then
        for _ in 0..30 {
            std::thread::sleep(Duration::from_millis(100));
            give(s.whole(APP, 0), true, qpc());
        }
        println!("\n{TOLD}");
        std::thread::sleep(60 * SEC);
        return;
    }
    let dir = TempDir::new("died");
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["a_crash_leaves_no_recording", "--exact", "--nocapture"])
        .env("CRASHES_IN", &dir.0)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let told = std::io::BufReader::new(child.stdout.take().unwrap()).lines().map_while(|l| l.ok()).any(|l| l.contains(TOLD));
    let during = names(&dir.0);
    child.kill().unwrap();
    child.wait().unwrap();
    let end = Instant::now() + 5 * SEC;
    while !names(&dir.0).is_empty() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(told && during.len() == 1, "it never recorded: {during:?}");
    assert!(names(&dir.0).is_empty(), "left of it: {:?}", names(&dir.0));
}

/// Whoever hears of the lock asks from a thread of his own, while others start and stop.
#[test]
fn a_cut_meets_a_start_or_a_stop_at_any_moment() {
    let dir = TempDir::new("cutrace");
    let (c, give) = late_phone();
    let mut s = Stream::default();
    give(s.whole(APP, 0), true, qpc());
    sees(&c, APP);
    let (mut cut, mut handed) = (0, 0);
    for i in 0..60 {
        let to = dir.0.join(format!("{i}.mp4"));
        give(s.whole(APP, 0), true, qpc());
        let stopping = i % 2 == 0;
        if stopping {
            c.record(&to, Order::default()).unwrap();
            std::thread::sleep(Duration::from_millis(700));
        }
        let on = qpc();
        let mut over = false;
        give(s.whole(SPOTLIGHT, 0), true, qpc());
        std::thread::scope(|t| {
            let a = t.spawn(|| if stopping { c.record_end().map(drop) } else { c.record(&to, Order::default()) });
            std::thread::sleep(Duration::from_micros(i * 150));
            let b = t.spawn(|| c.record_end_before(on));
            let twice = c.record_end_before(on);
            a.join().unwrap().ok();
            // a file that was handed over already is left alone: `stop` has to ask before, whether the phone is on
            let late = [b.join().unwrap(), twice].iter().all(|r| r.as_ref().is_err_and(|e| e.detail == "no recording is running"));
            (cut, handed) = if stopping && late { (cut, handed + 1) } else { (cut + 1, handed) };
            over = late;
        });
        if stopping && to.exists() && !over {
            assert!(!bytes_of(&to, SPOTLIGHT) && play(&to).iter().all(|p| p.2 == APP), "{i}");
        }
        if !stopping && over {
            // it began only after the cut, so it is a new one
            c.record_end().unwrap();
            std::fs::remove_file(&to).unwrap();
        }
        assert!(stopping || !to.exists(), "{i}: a start went through");
        assert!(c.recording().is_none(), "{i}");
    }
    println!("{cut} met a start or a stop, {handed} came after a stop");
    assert!(cut >= 20, "{cut}: the test met nothing");
}

/// The video must not claim time in which nobody saw the phone.
#[test]
fn a_cable_that_comes_out_ends_it_there_and_is_told() {
    let dir = TempDir::new("cable");
    let (c, give) = late_phone();
    let mut s = Stream::default();
    give(s.whole(APP, 0), true, qpc());
    sees(&c, APP);
    let to = dir.0.join("a.mp4");
    let began = Instant::now();
    c.record(&to, Order::default()).unwrap();
    std::thread::sleep(Duration::from_millis(800));
    give(&mut Stream::default(), false, qpc());
    let end = Instant::now() + 3 * SEC;
    while c.recording().is_some() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(c.recording().is_none(), "it still says that it records");
    // it ends 0.45 s after the loss, however late a busy PC hears of that, and none of these may be in the file
    let most = began.elapsed().as_secs_f64() - 0.4;
    std::thread::sleep(SEC);
    let r = c.record_end().unwrap();
    assert!(r.ended.as_ref().is_some_and(|e| e.contains("stopped coming")), "{r:?}");
    assert!((0.7..most).contains(&r.seconds) && (play(&to).last().unwrap().1 - r.seconds).abs() < 0.01, "{r:?}");
}
