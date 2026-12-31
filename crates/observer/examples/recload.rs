//! Measures a recording with pictures of full size: what of an ordinary minute is not in the file, and the memory it takes.
//! `recload film` writes 60 s of the simulated phone's Settings as raw yuv420p to stdout, 60 pictures a second: they rest, scroll,
//! and a page opens and closes. Make an H.264 stream with an access unit delimiter for each picture of it.
//! Whole pictures stand where an input of ours begins something: at 3, 6 and 7 of each 8 seconds.
//! `recload run <stream.h264> <new.mp4> <moments or 0> <threads of load>` records that stream while a look-out watches it. A key
//! goes out again and again, as that needs no pointer, and the film has none. The next part of it comes when the simulated phone has got it.
//! With `-` for the file it only decodes: what the recording adds is the difference.

#[path = "../tests/common/mod.rs"]
#[allow(dead_code)]
mod common;

use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::time::{Duration, Instant};

use capture::frame::{FR_IDR, FrameRecord};
use capture::ingest::{FrameSink, IngestSource, Link};
use capture::options::Options;
use common::{client, pc, quick};
use observer::{Config, Observer};
use phone::{Eyes, Frame, Order, Picture, Planes, Recorded, Recorder, VideoState};
use pipe::Service;
use proto::Result;
use proto::wire::Call;
use serde_json::json;
use testkit::{Model, Sim, Ui};
use vision::Ocr as _;

const RATE: u64 = 60;
const SECONDS: u64 = 60;

fn film() {
    let mut u = Ui::new(Model::PLUS, true);
    let mut t = Duration::from_secs(5);
    u.advance(t);
    u.open_app("Settings");
    t += Duration::from_secs(5);
    u.advance(t);
    let mut scrolled = 0.0;
    let mut out = std::io::BufWriter::with_capacity(8 << 20, std::io::stdout().lock());
    for n in 0..RATE * SECONDS {
        let at = (n % (8 * RATE)) as f64 / RATE as f64;
        if (3.0..4.2).contains(&at) {
            // quick at first and then ever slower, as iOS scrolls: down in one cycle and up in the next
            let left = (1.0 - (at - 3.0) / 1.2).powi(3);
            let to = 300.0 * if n / (8 * RATE) % 2 == 0 { 1.0 - left } else { left };
            u.jump(to - scrolled);
            scrolled = to;
        } else if n % (8 * RATE) == 6 * RATE {
            let p = u.place_of("General").expect("General is in view");
            u.tap(p);
        } else if n % (8 * RATE) == 7 * RATE {
            u.tap((30.0, 72.0));
        }
        t += Duration::from_nanos(1_000_000_000 / RATE);
        u.advance(t);
        let i = testkit::image_of(&u);
        for p in [&i.y, &i.u, &i.v] {
            out.write_all(p).expect("write");
        }
        if n == 0 {
            eprintln!("{} x {}", i.w, i.h);
        }
    }
}

struct Stream {
    data: Arc<Vec<u8>>,
    /// Where each picture begins, and the end.
    pictures: Arc<Vec<usize>>,
    sim: Sim,
    sent: Arc<AtomicU64>,
    /// So many parts of it are through.
    parts: Arc<AtomicU64>,
}

/// In pictures of 8 seconds: where the parts begin, which are what an input leads to.
const PARTS: [usize; 3] = [3 * RATE as usize, 6 * RATE as usize, 7 * RATE as usize];

impl IngestSource for Stream {
    fn open(&mut self, _: &Options, sink: &mut dyn FrameSink) -> std::result::Result<(), String> {
        sink.on_link(Link::Up);
        Ok(())
    }
    fn run(&mut self, stop: &AtomicBool, sink: &mut dyn FrameSink) -> std::result::Result<(), String> {
        let give = |i: usize, sink: &mut dyn FrameSink, whole: bool| {
            let mut r = FrameRecord { t_last_byte: capture::qpc::qpc(), flags: if whole { FR_IDR } else { 0 }, ..Default::default() };
            sink.on_picture(&self.data[self.pictures[i]..self.pictures[i + 1]], &mut r);
        };
        give(0, sink, true);
        let count = self.pictures.len() - 1;
        let begins: Vec<usize> = (0..count).filter(|i| PARTS.contains(&(i % (8 * RATE as usize)))).chain([count]).collect();
        let mut had = self.sim.inputs();
        for p in begins.windows(2) {
            // a still screen sends nothing
            while self.sim.inputs() == had {
                if stop.load(Relaxed) {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            had = self.sim.inputs();
            let began = Instant::now();
            for i in p[0]..p[1] {
                if stop.load(Relaxed) {
                    return Ok(());
                }
                let due = began + Duration::from_nanos((i - p[0]) as u64 * 1_000_000_000 / RATE);
                std::thread::sleep(due.saturating_duration_since(Instant::now()));
                give(i, sink, i == p[0]);
                self.sent.fetch_add(1, SeqCst);
            }
            self.parts.fetch_add(1, SeqCst);
        }
        while !stop.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    }
}

/// The simulated phone until `live`, and then the stream.
/// Reads each picture as the product does, for what that costs, and says what the simulated phone shows meanwhile: the same.
struct Words {
    of: Sim,
    sim: Arc<dyn vision::Ocr>,
    real: vision::WindowsOcr,
    live: AtomicBool,
}

impl vision::Ocr for Words {
    fn read(&self, p: &Planes, area: Option<vision::Rect>) -> Vec<vision::TextLine> {
        if !self.live.load(SeqCst) {
            return self.sim.read(p, area);
        }
        std::hint::black_box(self.real.read(p, area));
        self.of.latest().map(|f| self.sim.read(&f.planes(), area)).unwrap_or_default()
    }
}

struct Both {
    sim: Sim,
    camera: eyes::Camera,
    live: AtomicBool,
}

const FROM: u64 = 1 << 40;

struct Later(Frame);

impl Picture for Later {
    fn id(&self) -> u64 {
        self.0.id() + FROM
    }
    fn at(&self) -> Instant {
        self.0.at()
    }
    fn planes(&self) -> Planes<'_> {
        self.0.planes()
    }
    fn thumb(&self) -> (&[u8], usize, usize) {
        self.0.thumb()
    }
}

impl Both {
    fn of(&self) -> &dyn Eyes {
        if self.live.load(SeqCst) { &self.camera } else { &self.sim }
    }
    fn later(&self, f: Option<Frame>) -> Option<Frame> {
        if self.live.load(SeqCst) { f.map(|f| Arc::new(Later(f)) as Frame) } else { f }
    }
}

impl Recorder for Both {
    fn record(&self, to: &Path, order: Order) -> Result<()> {
        self.camera.record(to, order)
    }
    fn record_now(&self) {
        self.camera.record_now()
    }
    fn record_end(&self) -> Result<Recorded> {
        self.camera.record_end()
    }
    fn record_end_before(&self, at: u64) -> Result<Recorded> {
        self.camera.record_end_before(at)
    }
}

impl Eyes for Both {
    fn wake(&self) -> Result<()> {
        self.of().wake()
    }
    fn state(&self) -> VideoState {
        self.of().state()
    }
    fn latest(&self) -> Option<Frame> {
        self.later(self.of().latest())
    }
    fn newer(&self, id: u64, wait: Duration) -> Option<Frame> {
        self.later(self.of().newer(if self.live.load(SeqCst) { id.saturating_sub(FROM) } else { id }, wait))
    }
    fn recent(&self, id: u64) -> Option<Frame> {
        self.later(self.of().recent(if self.live.load(SeqCst) { id.saturating_sub(FROM) } else { id }))
    }
    fn small(&self, after: u64) -> Vec<Arc<phone::Small>> {
        if !self.live.load(SeqCst) {
            return self.sim.small(after);
        }
        self.camera.small(after.saturating_sub(FROM)).iter().map(|s| Arc::new(phone::Small { id: s.id + FROM, at: s.at, width: s.width, height: s.height, luma: s.luma.clone() })).collect()
    }
    fn demo_bar(&self, on: bool) -> Result<()> {
        self.sim.demo_bar(on)
    }
    fn recording(&self) -> Option<f64> {
        self.camera.recording()
    }
    fn stop(&self) {
        self.camera.stop();
        Eyes::stop(&self.sim);
    }
}

/// MB that belong to this process alone.
fn memory() -> f64 {
    use windows::Win32::System::{ProcessStatus::*, Threading::GetCurrentProcess};
    let mut m = PROCESS_MEMORY_COUNTERS_EX::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    unsafe { GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut m).cast(), size) }.expect("memory");
    m.PrivateUsage as f64 / 1e6
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.first().is_some_and(|a| a == "film") {
        return film();
    }
    let [_, from, to, moments, load] = &a[..] else { panic!("run <stream.h264> <new.mp4> <moments or 0> <threads of load>") };
    let data = Arc::new(std::fs::read(from).expect("the stream"));
    let mut pictures: Vec<usize> = data.windows(5).enumerate().filter(|(_, w)| w[..4] == [0, 0, 0, 1] && w[4] & 31 == 9).map(|(i, _)| i).collect();
    pictures.push(data.len());
    let count = pictures.len() - 1;
    let (pictures, parts, sent) = (Arc::new(pictures), Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
    let sim = Sim::new(testkit::Config { model: Model::PLUS, ..Default::default() });
    let (d, p, g, s, z) = (data.clone(), pictures.clone(), parts.clone(), sent.clone(), sim.clone());
    let source = eyes::Source::Wireless(eyes::Wireless::new(move || Box::new(Stream { data: d.clone(), pictures: p.clone(), sim: z.clone(), sent: s.clone(), parts: g.clone() })));
    let both = Arc::new(Both { sim: sim.clone(), camera: eyes::Camera::new(eyes::Config { source, ..Default::default() }), live: AtomicBool::new(false) });
    let pc = pc(vec![sim]);
    *pc.camera.lock().unwrap() = Some(both.clone());
    let words = Arc::new(Words { of: both.sim.clone(), sim: Arc::new(both.sim.ocr()), real: vision::WindowsOcr::new(&["en-US"]).expect("text recognition"), live: AtomicBool::new(false) });
    *pc.engine.lock().unwrap() = Some(words.clone());
    let obs = Arc::new(Observer::new(pc, Config { record_past_home: false, front_log: true, ..quick() }));
    let user = common::User::default();
    user.sits_at(&obs, |_| Some(true));
    let me = client(1, "recload");
    let call = |c: Call| obs.call(&me, c, &|_, _, _| {}, &|| false);
    let r = call(common::batch(json!([{ "do": "home" }, { "do": "open_app", "name": "Settings" }]), "none")).expect("Settings");
    assert!(r.body["ok"] == true, "{}", r.body);
    both.camera.wake().expect("wake");
    let end = Instant::now() + Duration::from_secs(20);
    while both.camera.latest().is_none() {
        assert!(Instant::now() < end, "no picture of the stream");
        std::thread::sleep(Duration::from_millis(20));
    }
    // a call reads the screen, too: what that takes is none of the recording's
    for _ in 0..5 {
        std::hint::black_box(words.real.read(&both.camera.latest().expect("a picture").planes(), None));
    }
    words.live.store(true, SeqCst);
    both.live.store(true, SeqCst);
    let over = Arc::new(AtomicBool::new(false));
    for _ in 0..load.parse::<u32>().expect("threads") {
        let over = over.clone();
        std::thread::spawn(move || while !over.load(Relaxed) { std::hint::spin_loop() });
    }
    // the same pictures decoded, and nothing recorded, is what the memory is measured against
    let before = memory();
    let mut start = json!({ "action": "start", "to": to });
    if moments != "0" {
        start["frames"] = json!(moments.parse::<u8>().expect("moments"));
    }
    if to != "-" {
        call(Call::Record { phone: None, cmd: serde_json::from_value(start).unwrap() }).expect("start");
    }
    let began = Instant::now();
    let done = Arc::new(AtomicBool::new(false));
    let seen = {
        let done = done.clone();
        std::thread::spawn(move || {
            let mut most = 0.0f64;
            while !done.load(Relaxed) {
                most = most.max(memory());
                std::thread::sleep(Duration::from_millis(20));
            }
            most
        })
    };
    let (mut went, mut not) = (0, Vec::new());
    let what = [(json!({ "do": "key", "keys": "down" }), "Settings"), (json!({ "do": "key", "keys": "return" }), "General"), (json!({ "do": "key", "keys": "escape" }), "Settings")];
    for (n, (what, page)) in what.iter().cycle().enumerate() {
        if began.elapsed() > Duration::from_secs(SECONDS) {
            break;
        }
        // with a picture in the answer, as most agents ask for
        match call(common::batch(json!([what]), "image")) {
            Ok(r) if r.body["ok"] == true => went += 1,
            Ok(r) => not.push(r.body["failed"]["detail"].to_string()),
            Err(e) => not.push(e.detail),
        }
        // what the film shows by then
        both.sim.ui(|u| u.stack = if *page == "General" { vec!["Settings", page] } else { vec![page] });
        let end = Instant::now() + Duration::from_secs(6);
        while parts.load(SeqCst) <= n as u64 && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    done.store(true, SeqCst);
    let most = seen.join().expect("the memory");
    println!("{went} inputs of ours went out, {} didn't: {:?}", not.len(), not);
    let ran = began.elapsed();
    let r = call(Call::Record { phone: None, cmd: proto::RecordCmd::Stop });
    let took = began.elapsed() - ran;
    over.store(true, SeqCst);
    println!("{} of {count} pictures sent, ran {:.1} s, stop took {:.1} s, memory {before:.0} MB before, {most:.0} MB at most", sent.load(SeqCst), ran.as_secs_f64(), took.as_secs_f64());
    println!("{:?}", r.map(|r| r.body.to_string()));
}
