//! Capture and CPU decode: USB thread -> decode thread -> newest frame.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use capture::frame::FrameRecord;
use capture::ingest::{FrameSink, IngestSource};
use capture::options::{Ingest, Options};
use capture::qpc::{qpc, ticks_to_us};
use capture::valeria::session::ValeriaStats;
use capture::{Codec, DecodeOptions, Decoder, OwnedFrame, Planes};

use crate::say;

pub struct Shot {
    pub seq: u64,
    pub at: Instant,
    frame: OwnedFrame,
}

impl Shot {
    pub fn planes(&self) -> Planes<'_> {
        self.frame.planes()
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let j = capture::jpeg::encode_i420(&self.planes(), 85)?;
        std::fs::write(path, j).map_err(|e| e.to_string())
    }
}

#[derive(Default)]
pub struct Timing {
    pub decode_ms: Vec<f32>,
    /// Last USB byte of a picture to its frame being readable.
    pub publish_ms: Vec<f32>,
    pub corrupt: u32,
    pub errors: u32,
    pub sizes: Vec<(u32, u32)>,
}

pub fn pct(v: &[f32], p: f64) -> f32 {
    let mut v = v.to_vec();
    v.sort_by(f32::total_cmp);
    v.get(((v.len() as f64 - 1.0) * p).round().max(0.0) as usize).copied().unwrap_or(0.0)
}

impl Timing {
    pub fn text(&self) -> String {
        let (d, l) = (&self.decode_ms, &self.publish_ms);
        format!(
            "{} frames {:?}, decode ms p50 {:.1} p95 {:.1} max {:.1}, last byte to frame ms p50 {:.1} p95 {:.1}, corrupt {}, errors {}",
            d.len(), self.sizes, pct(d, 0.5), pct(d, 0.95), pct(d, 1.0), pct(l, 0.5), pct(l, 0.95), self.corrupt, self.errors
        )
    }
}

#[derive(Default)]
pub struct Shared {
    latest: Mutex<Option<Arc<Shot>>>,
    cv: Condvar,
    pub timing: Mutex<Timing>,
    pub frames: AtomicU64,
}

struct Sink {
    tx: mpsc::Sender<(Vec<u8>, u64)>,
    params: Vec<u8>,
}

impl FrameSink for Sink {
    fn on_params(&mut self, annexb: &[u8]) {
        self.params = annexb.to_vec();
    }
    fn on_picture(&mut self, annexb: &[u8], rec: &mut FrameRecord) {
        // parameter sets travel in front of the picture they apply to
        let mut b = std::mem::take(&mut self.params);
        b.extend_from_slice(annexb);
        let _ = self.tx.send((b, rec.t_last_byte));
    }
    fn on_expected_size(&mut self, _: u32, _: u32) {}
}

fn decode_loop(rx: mpsc::Receiver<(Vec<u8>, u64)>, sh: &Shared) {
    let mut dec = match Decoder::new(Codec::H264, DecodeOptions::default()) {
        Ok(d) => d,
        Err(e) => return say!("decoder: {e}"),
    };
    let mut seq = 0;
    while let Ok((au, last_byte)) = rx.recv() {
        let t = Instant::now();
        let r = dec.decode(&au, seq as i64).map(|f| f.map(|f| (f.corrupt(), f.take())));
        let ms = t.elapsed().as_secs_f32() * 1000.0;
        let (corrupt, frame) = match r {
            Ok(Some(x)) => x,
            Ok(None) => continue,
            Err(_) => {
                sh.timing.lock().unwrap().errors += 1;
                continue;
            }
        };
        seq += 1;
        let size = (frame.planes().width, frame.planes().height);
        *sh.latest.lock().unwrap() = Some(Arc::new(Shot { seq, at: Instant::now(), frame }));
        sh.cv.notify_all();
        sh.frames.store(seq, Ordering::Relaxed);
        let mut tm = sh.timing.lock().unwrap();
        tm.decode_ms.push(ms);
        tm.publish_ms.push((ticks_to_us(qpc() as i64 - last_byte as i64) / 1000.0) as f32);
        tm.corrupt += corrupt as u32;
        if !tm.sizes.contains(&size) {
            tm.sizes.push(size);
        }
    }
}

pub struct Screen {
    pub shared: Arc<Shared>,
    /// Set once the USB session was opened.
    pub usb: Arc<OnceLock<Arc<ValeriaStats>>>,
    stop: Arc<AtomicBool>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl Screen {
    pub fn start(o: Options) -> Screen {
        let shared = Arc::new(Shared::default());
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let usb = Arc::new(OnceLock::new());
        let stats = usb.clone();
        let sh = shared.clone();
        let decode = std::thread::Builder::new().name("decode".into()).spawn(move || decode_loop(rx, &sh)).unwrap();
        let st = stop.clone();
        let usb_thread = std::thread::Builder::new()
            .name("usb-in".into())
            .spawn(move || {
                let mut sink = Sink { tx, params: Vec::new() };
                let mut src: Box<dyn IngestSource> = if o.ingest == Ingest::Replay {
                    capture::ingest::replay::create_for(&o.replay_path)
                } else {
                    let mut live = capture::ingest::usb::ValeriaUsbSource::default();
                    if let Err(e) = live.open(&o, &mut sink) {
                        return say!("capture: {e}");
                    }
                    if let Some(s) = live.stats() {
                        let _ = stats.set(s);
                    }
                    Box::new(live)
                };
                let opened = if o.ingest == Ingest::Replay { src.open(&o, &mut sink) } else { Ok(()) };
                if let Err(e) = opened.and_then(|()| src.run(&st, &mut sink)) {
                    say!("capture: {e}");
                }
                src.close();
            })
            .unwrap();
        Screen { shared, usb, stop, threads: vec![usb_thread, decode] }
    }

    pub fn latest(&self) -> Option<Arc<Shot>> {
        self.shared.latest.lock().unwrap().clone()
    }

    /// The next frame after `seq`, or None when none came in time (a still screen sends none).
    pub fn newer(&self, seq: u64, wait: Duration) -> Option<Arc<Shot>> {
        let g = self.shared.latest.lock().unwrap();
        let (g, _) = self.shared.cv.wait_timeout_while(g, wait, |s| s.as_ref().is_none_or(|s| s.seq <= seq)).unwrap();
        g.clone().filter(|s| s.seq > seq)
    }

    /// The newest frame once none has come for `quiet`, or after `most`.
    pub fn settled(&self, quiet: Duration, most: Duration) -> Option<Arc<Shot>> {
        let end = Instant::now() + most;
        let mut s = self.latest()?;
        while Instant::now() < end {
            match self.newer(s.seq, quiet) {
                Some(n) => s = n,
                None => break,
            }
        }
        Some(s)
    }

    pub fn take_timing(&self) -> Timing {
        std::mem::take(&mut *self.shared.timing.lock().unwrap())
    }

    fn wait_end(&mut self) {
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.wait_end();
    }
}

/// Decodes a recorded session at its own pace: the capture path without a phone.
pub fn replay(file: &str) -> i32 {
    let mut s = Screen::start(Options { ingest: Ingest::Replay, replay_path: file.into(), ..Options::default() });
    s.wait_end();
    let t = s.take_timing();
    say!("replay: {}", t.text());
    if let Some(f) = s.latest() {
        let p = crate::out_dir().join("replay-last.jpg");
        say!("last frame: {} {:?}", p.display(), f.save(&p));
        let t = Instant::now();
        for _ in 0..20 {
            let _ = capture::jpeg::encode_i420(&f.planes(), 80);
        }
        say!("native JPEG encode: {:.1} ms", t.elapsed().as_secs_f64() * 50.0);
    }
    (t.decode_ms.is_empty() || t.errors > 0) as i32
}
