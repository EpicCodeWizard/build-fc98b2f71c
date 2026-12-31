//! USB thread -> queue -> decode thread. The queue only grows when decoding falls behind; then the
//! decode thread works it off without publishing, and the phone is asked to wait.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::*};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use arc_swap::ArcSwapOption;
use capture::frame::{FR_IDR, FR_PHONE_TIME, FrameRecord};
use capture::ingest::{FrameSink, Link};
use capture::options::{Control, Options};
use capture::qpc::{freq, qpc, ticks_to_us};
use capture::valeria::packets::AudioFormat;
use capture::{Codec, DecodeOptions, Decoder};

use crate::feed::Feed;
use crate::record::{self, Tap};
use crate::store::{Pic, Publisher, Store};

/// A picture older than this is not current when a newer one has already arrived.
const FRESH: Duration = Duration::from_millis(25);
/// Undecoded pictures before the phone is asked to wait.
const HOLD: u64 = 3;
/// Undecoded pictures the queue has room for. A recording can fill it, the phone can't.
pub const QUEUE: usize = 1024;
/// This many bad pictures in a row need a new session, which starts with a whole picture.
const BAD: u32 = 5;
/// How soon a recording goes on once a still screen may be shown again.
const LOOK: Duration = Duration::from_millis(50);
/// No picture takes this long from the phone unless something here was busy.
const HELD: Duration = Duration::from_millis(150);

/// One picture as Annex B, parameter sets in front when they changed.
pub struct Au {
    pub buf: Vec<u8>,
    /// Bytes of parameter sets in front.
    pub params: usize,
    /// QPC of its last byte.
    pub at: u64,
    pub idr: bool,
    /// QPC of when it was handed over. The decoder and everyone after it had it later.
    pub came: u64,
    /// QPC by which it is judged whether it may show something private.
    pub shown: u64,
    /// QPC of when the phone showed it, if it says so.
    taken: Option<u64>,
    epoch: u64,
}

pub enum Msg {
    Au(Au),
    /// Look at the recorder now, though no picture came.
    Poke(u64),
    End,
}

/// Buffers on their way back to the USB thread, by size: most pictures are small, whole ones ten
/// times as large, and in one pool every buffer would grow to the largest.
pub struct Spares([Receiver<Vec<u8>>; 3]);
#[derive(Clone)]
pub struct Returns([SyncSender<Vec<u8>>; 3]);

const SIZES: [usize; 3] = [64 << 10, 256 << 10, 1 << 20];

pub fn spares() -> (Returns, Spares) {
    let (a, b, c) = (sync_channel(128), sync_channel(64), sync_channel(8));
    (Returns([a.0, b.0, c.0]), Spares([a.1, b.1, c.1]))
}

impl Spares {
    fn get(&self, bytes: usize) -> Vec<u8> {
        let i = SIZES.iter().position(|&s| bytes <= s).unwrap_or(2);
        self.0[i].try_recv().unwrap_or_else(|_| Vec::with_capacity(SIZES[i]))
    }
}

impl Returns {
    fn put(&self, b: Vec<u8>) {
        if let Some(i) = SIZES.iter().rposition(|&s| b.capacity() >= s) {
            let _ = self.0[i].try_send(b);
        }
    }
}

const STALLED: &str = "Nothing comes from the iPhone over Wi-Fi at the moment, so its screen may have changed.";

pub const CONNECTING: u8 = 0;
pub const UP: u8 = 1;
pub const DOWN: u8 = 2;

/// One capture session as other threads see it.
pub struct Flow {
    pub control: Arc<Control>,
    pub link: AtomicU8,
    /// QPC of the last change of `link`.
    pub link_at: AtomicU64,
    /// A picture was decoded since the link came up.
    pub seen: AtomicBool,
    /// QPC of the first black picture in a row; 0 when the newest is not black.
    pub black_since: AtomicU64,
    /// Nothing came for too long over a link that should have brought something: the newest picture may be an old one.
    pub stalled: AtomicBool,
    /// Only a new session can help.
    pub broken: AtomicBool,
    pub trouble: Mutex<Option<String>>,
    /// The number of the newest request to look at the recorder, and of the newest that was heard.
    pub poked: AtomicU64,
    pub heard: AtomicU64,
    arrived: AtomicU64,
    done: AtomicU64,
    /// Arrival times, by picture number.
    times: Box<[AtomicU64]>,
}

impl Flow {
    pub fn new(control: Arc<Control>) -> Flow {
        Flow {
            control,
            link: AtomicU8::new(CONNECTING),
            link_at: AtomicU64::new(qpc()),
            seen: AtomicBool::new(false),
            black_since: AtomicU64::new(0),
            stalled: AtomicBool::new(false),
            broken: AtomicBool::new(false),
            trouble: Mutex::new(None),
            poked: AtomicU64::new(0),
            heard: AtomicU64::new(0),
            arrived: AtomicU64::new(0),
            done: AtomicU64::new(0),
            times: (0..QUEUE + 8).map(|_| AtomicU64::new(0)).collect(),
        }
    }

    fn time(&self, n: u64) -> &AtomicU64 {
        &self.times[(n % self.times.len() as u64) as usize]
    }

    pub fn depth(&self) -> u64 {
        self.arrived.load(SeqCst).saturating_sub(self.done.load(SeqCst))
    }

    /// A picture arrived a while ago and is still not readable.
    pub fn behind(&self) -> bool {
        let d = self.done.load(SeqCst);
        self.arrived.load(SeqCst) > d && age(self.time(d).load(Relaxed)) > FRESH
    }

    fn arrive(&self, at: u64) {
        self.time(self.arrived.load(Relaxed)).store(at, Relaxed);
        self.arrived.fetch_add(1, SeqCst);
        if self.depth() >= HOLD {
            self.control.hold.store(true, SeqCst);
            // the decoder may have caught up in between, and then nobody else would clear it
            if self.depth() <= 1 {
                self.control.hold.store(false, SeqCst);
            }
        }
    }

    fn finish(&self) {
        self.done.fetch_add(1, SeqCst);
        if self.depth() <= 1 {
            self.control.hold.store(false, SeqCst);
        }
    }

    pub fn set_link(&self, link: u8, why: Option<&str>) {
        *self.trouble.lock().unwrap_or_else(|e| e.into_inner()) = why.map(str::to_owned);
        self.seen.store(false, SeqCst);
        self.stalled.store(false, SeqCst);
        self.black_since.store(0, SeqCst);
        self.link_at.store(qpc(), SeqCst);
        self.link.store(link, SeqCst);
    }
}

pub fn age(at: u64) -> Duration {
    Duration::from_micros(ticks_to_us(qpc() as i64 - at as i64).max(0.0) as u64)
}

/// Runs on the USB thread. Copies each picture out of the USB ring into a pooled buffer.
pub struct Sink {
    pub flow: Arc<Flow>,
    pub store: Arc<Store>,
    pub tx: SyncSender<Msg>,
    pub spare: Spares,
    pub params: Vec<u8>,
    pub tap: Arc<ArcSwapOption<Tap>>,
    pub format: Arc<Mutex<Option<AudioFormat>>>,
    pub meter: Arc<Meter>,
}

impl FrameSink for Sink {
    fn on_link(&mut self, link: Link) {
        // whatever was shown before is not current any more
        self.store.epoch.fetch_add(1, SeqCst);
        match link {
            Link::Up => {
                self.meter.sessions.fetch_add(1, Relaxed);
                self.flow.set_link(UP, None)
            }
            Link::Down(e) => {
                self.flow.set_link(DOWN, Some(e));
                if let Some(t) = &*self.tap.load() {
                    t.lose();
                }
            }
        }
        self.store.ring();
    }

    fn on_stall(&mut self, stalled: bool) {
        *self.flow.trouble.lock().unwrap_or_else(|e| e.into_inner()) = stalled.then(|| STALLED.to_owned());
        self.flow.stalled.store(stalled, SeqCst);
        self.store.ring();
    }

    fn on_params(&mut self, annexb: &[u8]) {
        self.params.clear();
        self.params.extend_from_slice(annexb);
    }

    fn on_picture(&mut self, annexb: &[u8], rec: &mut FrameRecord) {
        let mut buf = self.spare.get(self.params.len() + annexb.len());
        buf.clear();
        buf.extend_from_slice(&self.params);
        buf.extend_from_slice(annexb);
        let params = std::mem::take(&mut self.params).len();
        let epoch = self.store.epoch.load(Relaxed);
        let came = qpc();
        // this thread may have been held up before it could stamp the picture: then the phone's own time counts
        let held = rec.flags & FR_PHONE_TIME != 0 && age(rec.phone_pts_qpc) > HELD;
        let shown = if held { rec.t_last_byte.min(rec.phone_pts_qpc) } else { rec.t_last_byte };
        self.flow.arrive(rec.t_last_byte);
        let taken = (rec.flags & FR_PHONE_TIME != 0).then_some(rec.phone_pts_qpc.min(rec.t_last_byte));
        let _ = self.tx.send(Msg::Au(Au { buf, params, taken, at: rec.t_last_byte, idr: rec.flags & FR_IDR != 0, came, shown, epoch }));
    }

    fn on_expected_size(&mut self, _: u32, _: u32) {}

    fn on_audio(&mut self, pcm: &[u8]) {
        self.on_audio_at(pcm, qpc());
    }

    fn on_audio_at(&mut self, pcm: &[u8], at: u64) {
        if let Some(t) = &*self.tap.load() {
            t.pcm(pcm, at);
        }
    }

    fn on_audio_format(&mut self, f: &AudioFormat) {
        *self.format.lock().unwrap_or_else(|e| e.into_inner()) = Some(*f);
    }
}

const SAMPLES: usize = 4096;

/// Written by the decode thread, read by anyone, without a lock.
pub struct Meter {
    pub decoded: AtomicU64,
    pub published: AtomicU64,
    pub skipped: AtomicU64,
    pub corrupt: AtomicU64,
    pub errors: AtomicU64,
    pub sessions: AtomicU64,
    decode_us: Box<[AtomicU32]>,
    publish_us: Box<[AtomicU32]>,
}

impl Default for Meter {
    fn default() -> Self {
        let ring = || (0..SAMPLES).map(|_| AtomicU32::new(0)).collect();
        Meter {
            decoded: AtomicU64::new(0),
            published: AtomicU64::new(0),
            skipped: AtomicU64::new(0),
            corrupt: AtomicU64::new(0),
            errors: AtomicU64::new(0),
            sessions: AtomicU64::new(0),
            decode_us: ring(),
            publish_us: ring(),
        }
    }
}

impl Meter {
    fn sample(n: &AtomicU64, ring: &[AtomicU32], v: Duration) {
        let i = n.load(Relaxed);
        ring[i as usize % SAMPLES].store(v.as_micros().min(u32::MAX as u128) as u32, Relaxed);
        n.store(i + 1, Release);
    }

    /// Milliseconds of samples `from..to`, the newest [`SAMPLES`] of them.
    fn read(ring: &[AtomicU32], from: u64, to: u64) -> Vec<f32> {
        (from.max(to.saturating_sub(SAMPLES as u64))..to).map(|i| ring[i as usize % SAMPLES].load(Relaxed) as f32 / 1000.0).collect()
    }

    /// Everything after `before`, which becomes now.
    pub fn since(&self, before: &mut crate::Stats) -> crate::Stats {
        let now = crate::Stats {
            decoded: self.decoded.load(Acquire),
            published: self.published.load(Acquire),
            skipped: self.skipped.load(Relaxed),
            corrupt: self.corrupt.load(Relaxed),
            errors: self.errors.load(Relaxed),
            sessions: self.sessions.load(Relaxed),
            ..Default::default()
        };
        let b = std::mem::replace(before, now.clone());
        crate::Stats {
            decoded: now.decoded - b.decoded,
            published: now.published - b.published,
            skipped: now.skipped - b.skipped,
            corrupt: now.corrupt - b.corrupt,
            errors: now.errors - b.errors,
            sessions: now.sessions - b.sessions,
            decode_ms: Self::read(&self.decode_us, b.decoded, now.decoded),
            publish_ms: Self::read(&self.publish_us, b.published, now.published),
        }
    }
}

pub struct DecodeThread {
    pub flow: Arc<Flow>,
    pub store: Arc<Store>,
    pub rx: Receiver<Msg>,
    pub spare: Returns,
    pub tap: Arc<ArcSwapOption<Tap>>,
    pub meter: Arc<Meter>,
    pub options: Options,
}

impl DecodeThread {
    pub fn run(self) {
        let plan = capture::tuning::hot_decode(&self.options);
        let hot = winbase::thread::hot(&plan);
        capture::tuning::log_hot("decode", &hot);
        let mut dec = match Decoder::new(Codec::H264, DecodeOptions::default()) {
            Ok(d) => d,
            Err(e) => {
                *self.flow.trouble.lock().unwrap_or_else(|e| e.into_inner()) = Some(e);
                self.flow.broken.store(true, SeqCst);
                return;
            }
        };
        dec.tune_threads(&plan);
        let mut out = Publisher::new(self.store.clone());
        let mut feed = Feed::new();
        let mut queue: VecDeque<Msg> = VecDeque::with_capacity(QUEUE);
        let mut bad = 0u32;
        loop {
            if queue.is_empty() {
                let next = if feed.waits() { self.rx.recv_timeout(LOOK) } else { self.rx.recv().map_err(|_| RecvTimeoutError::Disconnected) };
                match next {
                    Ok(m) => queue.push_back(m),
                    Err(RecvTimeoutError::Timeout) => {
                        feed.idle(&self.tap);
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
            queue.extend(self.rx.try_iter());
            // nothing before the last whole picture is worth decoding
            let mut skip = queue.iter().rposition(|m| matches!(m, Msg::Au(a) if a.idr)).unwrap_or(0);
            while let Some(m) = queue.pop_front() {
                if self.flow.control.cancel.load(Relaxed) {
                    return; // stopping: nobody wants the rest
                }
                let au = match m {
                    Msg::Au(a) => a,
                    Msg::Poke(n) => {
                        feed.idle(&self.tap);
                        self.flow.heard.fetch_max(n, SeqCst);
                        skip = skip.saturating_sub(1);
                        continue;
                    }
                    Msg::End => return,
                };
                if skip > 0 {
                    skip -= 1;
                    if au.params > 0 {
                        let _ = dec.decode(feed.for_decoder(&au, true), 0); // later pictures need them
                    }
                    self.meter.skipped.fetch_add(1, Relaxed);
                    self.pass_on(&mut feed, au, None);
                    self.flow.finish();
                    continue;
                }
                let shown = self.picture(&mut dec, &mut out, &mut feed, &au);
                bad = if shown.is_ok() { 0 } else { bad + 1 };
                if bad == BAD {
                    self.flow.broken.store(true, SeqCst);
                }
                self.pass_on(&mut feed, au, shown.unwrap_or(None));
                self.flow.finish();
                self.store.ring();
                break;
            }
        }
    }

    fn pass_on(&self, feed: &mut Feed, au: Au, shown: Option<Arc<Pic>>) {
        if let Some(b) = feed.add(au, shown, &self.tap) {
            self.spare.put(b);
        }
    }

    /// What was published. Err when the picture is unusable.
    fn picture(&self, dec: &mut Decoder, out: &mut Publisher, feed: &mut Feed, au: &Au) -> Result<Option<Arc<Pic>>, ()> {
        let t = Instant::now();
        let f = match dec.decode(feed.for_decoder(au, false), 0) {
            Ok(Some(f)) => f,
            // parameter sets alone, or a picture that needs more input: not an error
            Ok(None) => return Ok(None),
            Err(_) => {
                self.meter.errors.fetch_add(1, Relaxed);
                return Err(());
            }
        };
        let took = t.elapsed();
        Meter::sample(&self.meter.decoded, &self.meter.decode_us, took);
        if f.corrupt() {
            self.meter.corrupt.fetch_add(1, Relaxed);
            return Err(());
        }
        let p = f.planes();
        let crop = feed.crop(p.width, p.height);
        let old = age(au.at);
        if old > FRESH && self.flow.depth() > 1 {
            self.meter.skipped.fetch_add(1, Relaxed);
            return Ok(None);
        }
        let shown = out.publish(f, Instant::now() - old, au.taken.and_then(|t| Instant::now().checked_sub(age(t))), au.epoch, crop);
        if shown.black {
            let _ = self.flow.black_since.compare_exchange(0, qpc(), SeqCst, SeqCst);
        } else {
            self.flow.black_since.store(0, SeqCst);
        }
        self.flow.seen.store(true, SeqCst);
        Meter::sample(&self.meter.published, &self.meter.publish_us, age(au.at));
        Ok(Some(shown.pic))
    }
}

/// QPC ticks to the recorder's 90 kHz.
pub fn ticks_to_90k(t: u64) -> u64 {
    (t as u128 * record::VIDEO_SCALE as u128 / freq() as u128) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn behind_and_hold_follow_the_queue() {
        let f = Flow::new(Arc::default());
        let hold = |f: &Flow| f.control.hold.load(SeqCst);
        assert!(!f.behind());
        f.arrive(qpc());
        assert!(!f.behind(), "just came");
        f.finish();
        let old = qpc() - freq() / 10;
        (0..HOLD).for_each(|_| f.arrive(old));
        assert!(f.behind() && hold(&f));
        f.finish();
        assert!(f.behind() && hold(&f));
        f.finish();
        assert!(!hold(&f), "one left: the phone may send again");
        f.finish();
        assert!(!f.behind() && f.depth() == 0);
    }

    #[test]
    fn stats_are_what_came_since() {
        let m = Meter::default();
        let mut before = crate::Stats::default();
        for i in 0..5000 {
            Meter::sample(&m.decoded, &m.decode_us, Duration::from_micros(i));
        }
        assert_eq!(m.since(&mut before).decode_ms.len(), SAMPLES);
        Meter::sample(&m.decoded, &m.decode_us, Duration::from_millis(7));
        let s = m.since(&mut before);
        assert_eq!((s.decoded, s.decode_ms), (1, vec![7.0]));
    }
}
