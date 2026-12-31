//! The simulated phone filmed by the real recorder, at 1/8 size.

#[path = "../../../eyes/tests/common/mod.rs"]
#[allow(dead_code)]
pub mod film;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::time::{Duration, Instant};

use capture::frame::{FR_IDR, FrameRecord};
use capture::ingest::{FrameSink, IngestSource, Link};
use capture::options::Options;
use phone::{Eyes, Frame, Order, Recorded, Recorder, VideoState};
use proto::Result;
use testkit::Sim;

/// Sends what the phone shows as a video, as a cable does.
struct Cable {
    sim: Sim,
    /// So long each picture is on its way.
    lag: Duration,
    /// The newest one that has got through.
    through: Arc<AtomicU64>,
}

impl IngestSource for Cable {
    fn open(&mut self, _: &Options, sink: &mut dyn FrameSink) -> std::result::Result<(), String> {
        sink.on_link(Link::Up);
        Ok(())
    }
    fn run(&mut self, stop: &AtomicBool, sink: &mut dyn FrameSink) -> std::result::Result<(), String> {
        let (mut last, mut s) = (0, film::Stream::default());
        while !stop.load(Relaxed) {
            let Some(f) = self.sim.newer(last, Duration::from_millis(20)) else { continue };
            last = f.id();
            let (px, w, h) = f.thumb();
            s.data.clear();
            s.drawn(|x, y| if x < w && y < h { px[y * w + x] } else { 128 });
            let mut r = FrameRecord { t_last_byte: capture::qpc::qpc(), flags: FR_IDR, ..Default::default() };
            std::thread::sleep(self.lag);
            sink.on_picture(&s.data, &mut r);
            self.through.store(last, SeqCst);
        }
        Ok(())
    }
}

/// The simulated phone's eyes, with the real recorder.
pub struct Filmed {
    sim: Sim,
    camera: eyes::Camera,
    closes: Duration,
    through: Arc<AtomicU64>,
}

impl Filmed {
    /// `closes`: so long it takes until a recording that was cut is closed, as on a slow disk.
    pub fn eyes(sim: &Sim, lag: Duration, closes: Duration) -> Arc<dyn Eyes> {
        let through = Arc::new(AtomicU64::new(0));
        let (from, t) = (sim.clone(), through.clone());
        let source = eyes::Source::Wireless(eyes::Wireless::new(move || Box::new(Cable { sim: from.clone(), lag, through: t.clone() })));
        Arc::new(Filmed { sim: sim.clone(), camera: eyes::Camera::new(eyes::Config { source, ..Default::default() }), closes, through })
    }

    /// On a real phone the observer and the recorder get the same pictures in the same order: nobody sees one that the
    /// recorder doesn't have yet.
    fn seen(&self, f: Option<Frame>) -> Option<Frame> {
        let end = Instant::now() + Duration::from_secs(5);
        while self.camera.recording().is_some() && f.as_ref().is_some_and(|f| f.id() > self.through.load(SeqCst)) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(1));
        }
        f
    }
}

impl Recorder for Filmed {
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
        let r = self.camera.record_end_before(at);
        std::thread::sleep(self.closes);
        r
    }
}

impl Eyes for Filmed {
    fn wake(&self) -> Result<()> {
        self.sim.wake()
    }
    fn state(&self) -> VideoState {
        Eyes::state(&self.sim)
    }
    fn latest(&self) -> Option<Frame> {
        self.seen(self.sim.latest())
    }
    fn newer(&self, id: u64, wait: Duration) -> Option<Frame> {
        self.seen(self.sim.newer(id, wait))
    }
    fn recent(&self, id: u64) -> Option<Frame> {
        self.sim.recent(id)
    }
    fn small(&self, after: u64) -> Vec<Arc<phone::Small>> {
        self.sim.small(after)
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
