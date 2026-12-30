//! The phone's video connection: read, decrypt in place, Annex B in place, hand over. No queue and
//! no thread in between, so the reader's thread is the one that calls the [`FrameSink`].
//!
//! The connection outlives its readers: iOS starts mirroring only by hand, so it must not end when
//! capture restarts. While nobody reads, the session's own thread keeps it drained (iOS lowers its
//! frame rate when the socket fills up) and in step with the cipher. A phone sends a whole picture
//! only at the start and after a rotation or a wake, so the pictures since the last one are kept
//! for the next reader, up to a limit.

use std::io::{ErrorKind, Read};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering::*};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use capture::frame::{FR_IDR, FR_PHONE_TIME, FrameRecord};
use capture::ingest::{FrameSink, Link};
use winbase::qpc::{qpc, ticks_to_us, us_to_ticks};

use crate::protocol::mirror::{self, Codec, CodecConfig, Header, StreamCipherState};
use crate::protocol::timing::ntp_to_us;

/// How long a read waits before it looks at the stop flags.
pub const POLL: Duration = Duration::from_millis(20);
/// What is kept for the next reader. Decoding this much takes it seconds.
const KEEP_BYTES: usize = 48 << 20;
const KEEP_PICTURES: usize = 1800;
/// The phone sends something once a second on this connection, also while its screen is still. After more than two of
/// them are missing, nobody knows what it shows.
pub const STALL: Duration = Duration::from_millis(2200);
/// After that, what comes first was on its way for long. Without a time on it, it takes this many packets in the
/// phone's own rhythm to be in step again: what had piled up comes faster.
const STEADY: u32 = 2;
const RHYTHM: Duration = Duration::from_millis(500);
/// A picture this young is the screen of now.
const NOW: Duration = Duration::from_millis(500);
/// One older than this counts from when the phone took it. No picture takes that long unless something was busy.
const LATE: Duration = Duration::from_millis(150);
/// This many pictures in a row that don't decrypt to H.264: the key is wrong.
const BAD: u32 = 5;
/// Video times come without the 1900 to 1970 offset that timing packets have.
const NTP_UNIX_US: i64 = 2_208_988_800 * 1_000_000;

/// What other threads can see of a session.
pub struct Live {
    /// The phone's clock minus ours in us; `i64::MIN` until it is known.
    pub offset: AtomicI64,
    /// QPC of the last sign of life of any kind.
    pub seen: AtomicU64,
    /// QPC of the last picture; 0 before the first.
    pub picture: AtomicU64,
    /// The video connection is up.
    pub streaming: AtomicBool,
    /// QPC since when the phone's display is off; 0 while it is on.
    pub paused: AtomicU64,
    /// Nothing came on the video connection for [`STALL`], or what comes is that old.
    pub stalled: AtomicBool,
    pub pictures: AtomicU64,
    pub whole: AtomicU64,
    pub bad: AtomicU64,
    /// Width << 16 | height of the pictures, and of the phone's screen.
    pub size: AtomicU32,
    pub screen: AtomicU32,
    /// Phone to PC in us, smoothed; 0 while unknown.
    pub age_us: AtomicU64,
}

impl Default for Live {
    fn default() -> Live {
        Live {
            offset: AtomicI64::new(i64::MIN),
            seen: AtomicU64::new(qpc()),
            picture: Default::default(),
            streaming: Default::default(),
            paused: Default::default(),
            stalled: Default::default(),
            pictures: Default::default(),
            whole: Default::default(),
            bad: Default::default(),
            size: Default::default(),
            screen: Default::default(),
            age_us: Default::default(),
        }
    }
}

impl Live {
    pub fn alive(&self) {
        self.seen.store(qpc(), Relaxed);
    }

    /// One of the phone's times as our QPC, if that makes it a few minutes old at most.
    pub fn to_qpc(&self, phone_us: i64) -> Option<u64> {
        let offset = self.offset.load(Relaxed);
        if offset == i64::MIN {
            return None;
        }
        let (now, at) = (qpc(), crate::protocol::timing::now_us());
        [0, NTP_UNIX_US].into_iter().find_map(|epoch| {
            let age = at.wrapping_sub(phone_us.wrapping_add(epoch).wrapping_sub(offset));
            (-1_000_000..600_000_000).contains(&age).then(|| now.saturating_add_signed(-us_to_ticks(age as f64)))
        })
    }
}

fn age(at: u64) -> Duration {
    Duration::from_micros(ticks_to_us(qpc() as i64 - at as i64).max(0.0) as u64)
}

/// The pictures since the last whole one, back to back.
#[derive(Default)]
struct Kept {
    bytes: Vec<u8>,
    /// End of each picture in `bytes`, and its record.
    ends: Vec<(usize, FrameRecord)>,
    /// `bytes` starts with a whole picture and nothing is missing.
    whole: bool,
}

impl Kept {
    fn add(&mut self, b: &[u8], rec: &FrameRecord) {
        if rec.flags & FR_IDR != 0 {
            self.clear();
            self.whole = true;
        } else if self.bytes.len() + b.len() > KEEP_BYTES || self.ends.len() >= KEEP_PICTURES {
            self.clear();
        }
        if self.whole {
            self.bytes.extend_from_slice(b);
            self.ends.push((self.bytes.len(), *rec));
        }
    }

    fn clear(&mut self) {
        self.bytes.clear();
        self.ends.clear();
        self.whole = false;
    }
}

pub enum Step {
    /// Nothing came for [`POLL`].
    Quiet,
    Took,
    /// Why it ended.
    Over(String),
}

type Ended = Box<dyn Fn() -> bool + Send>;

pub struct Mirror {
    sock: TcpStream,
    cipher: StreamCipherState,
    /// Someone ended the session.
    ended: Ended,
    live: Arc<Live>,
    head: [u8; mirror::HEADER_LEN],
    /// The packet being read; stays allocated.
    body: Vec<u8>,
    /// Bytes read of header plus body.
    got: usize,
    config: Option<CodecConfig>,
    starts: Vec<u32>,
    scratch: Vec<u8>,
    kept: Kept,
    /// The reader can't follow until a whole picture comes.
    lost: bool,
    paused: bool,
    /// See [`Live::stalled`].
    stalled: bool,
    /// Packets in the phone's rhythm since then.
    steady: u32,
    /// QPC of the last whole packet; 0 before the first.
    heard: u64,
    /// The time given to the last picture.
    stamp: u64,
    seq: u64,
    bad: u32,
    latency_us: i64,
}

/// What the user can do about pictures that can't be decoded any more.
const AGAIN: &str = "The picture can't be picked up in the middle: turn Screen Mirroring off and on again on the iPhone.";
pub const LOCKED: &str = "The iPhone's display is off.";

impl Mirror {
    pub fn new(sock: TcpStream, key: &[u8; 16], iv: &[u8; 16], latency_ms: i64, ended: Ended, live: Arc<Live>) -> std::io::Result<Mirror> {
        sock.set_nonblocking(false)?;
        sock.set_nodelay(true)?;
        sock.set_read_timeout(Some(POLL))?;
        // a whole picture can come in without waiting for window updates
        let _ = socket2::SockRef::from(&sock).set_recv_buffer_size(4 << 20);
        Ok(Mirror {
            sock,
            cipher: StreamCipherState::new(key, iv),
            ended,
            live,
            head: [0; mirror::HEADER_LEN],
            body: vec![0; 1 << 20],
            got: 0,
            config: None,
            starts: Vec::with_capacity(64),
            scratch: Vec::new(),
            kept: Kept::default(),
            lost: false,
            paused: false,
            stalled: false,
            steady: 0,
            heard: 0,
            stamp: 0,
            seq: 0,
            bad: 0,
            latency_us: latency_ms * 1000,
        })
    }

    /// Brings a reader that just came up to date.
    pub fn greet(&mut self, sink: &mut dyn FrameSink) {
        self.lost = !self.kept.whole && self.live.pictures.load(Relaxed) > 0;
        self.tell_link(sink);
        self.tell_format(sink);
        let mut from = 0;
        for (end, rec) in &self.kept.ends {
            sink.on_picture(&self.kept.bytes[from..*end], &mut rec.clone());
            from = *end;
        }
    }

    fn tell_link(&self, sink: &mut dyn FrameSink) {
        sink.on_link(match (self.paused, self.lost) {
            (true, _) => Link::Down(LOCKED),
            (_, true) => Link::Down(AGAIN),
            _ => Link::Up,
        });
        if self.stalled && !self.paused && !self.lost {
            sink.on_stall(true);
        }
    }

    fn stall(&mut self, stalled: bool, sink: &mut Option<&mut dyn FrameSink>) {
        self.steady = 0;
        if self.stalled != stalled {
            self.stalled = stalled;
            self.live.stalled.store(stalled, SeqCst);
            if let Some(s) = sink.as_deref_mut().filter(|_| !self.paused && !self.lost) {
                s.on_stall(stalled);
            }
        }
    }

    fn silent(&self) -> bool {
        self.heard != 0 && age(self.heard) > STALL
    }

    fn tell_format(&self, sink: &mut dyn FrameSink) {
        if let Some(c) = &self.config {
            let s = self.live.size.load(Relaxed);
            sink.on_expected_size(s >> 16, s & 0xffff);
            sink.on_params(&c.annexb);
        }
    }

    /// Reads one packet, or gives up after [`POLL`] and goes on where it was the next time.
    pub fn step(&mut self, mut sink: Option<&mut dyn FrameSink>) -> Step {
        const HEAD: usize = mirror::HEADER_LEN;
        loop {
            if (self.ended)() {
                return Step::Over("The iPhone stopped mirroring.".into());
            }
            // also in the middle of a large packet: then the screen has changed, and nobody can see to what
            if self.silent() {
                self.stall(true, &mut sink);
            }
            let need = if self.got < HEAD { HEAD } else { HEAD + Header::parse(&self.head).payload_size as usize };
            if self.got >= HEAD && self.got == need {
                self.got = 0;
                self.live.alive();
                return self.packet(sink);
            }
            let buf = if self.got < HEAD { &mut self.head[self.got..] } else { &mut self.body[self.got - HEAD..need - HEAD] };
            match self.sock.read(buf) {
                Ok(0) => return Step::Over("The iPhone closed the video connection.".into()),
                Ok(n) => {
                    self.got += n;
                    if self.got == HEAD {
                        let size = Header::parse(&self.head).payload_size as usize;
                        if size > mirror::MAX_PAYLOAD {
                            return Step::Over("The iPhone sent something that isn't video.".into());
                        }
                        // grows to the largest once
                        if self.body.len() < size {
                            self.body.resize(size, 0);
                        }
                    }
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => return Step::Quiet,
                Err(_) => return Step::Over("The Wi-Fi connection to the iPhone dropped.".into()),
            }
        }
    }

    fn packet(&mut self, mut sink: Option<&mut dyn FrameSink>) -> Step {
        let at = qpc();
        let gap = if self.heard == 0 { Duration::ZERO } else { age(self.heard) };
        self.heard = at;
        if self.stalled {
            // it may send two kinds each second, one right after the other
            self.steady += (RHYTHM..STALL).contains(&gap) as u32;
            if self.steady >= STEADY {
                self.stall(false, &mut sink);
            }
        }
        let h = Header::parse(&self.head);
        match h.payload_type {
            mirror::TYPE_VIDEO => self.picture(&h, at, sink),
            mirror::TYPE_CODEC => self.format(&h, sink),
            // heartbeats and once a second a report
            _ => Step::Took,
        }
    }

    fn picture(&mut self, h: &Header, at: u64, mut sink: Option<&mut dyn FrameSink>) -> Step {
        let taken = self.live.to_qpc(ntp_to_us(h.ntp_raw).wrapping_sub(self.latency_us));
        let p = &mut self.body[..h.payload_size as usize];
        // always, or the keystream falls out of step
        self.cipher.apply(p);
        let Some(c) = &self.config else { return Step::Took };
        let nals = if c.nal_len_size == 4 {
            mirror::annexb_in_place(p, c.codec, &mut self.starts)
        } else {
            mirror::annexb_copy(p, c.nal_len_size, c.codec, &mut self.scratch, &mut self.starts)
        };
        let Ok(nals) = nals else {
            self.live.bad.fetch_add(1, Relaxed);
            self.bad += 1;
            // the pictures after it build on it
            self.kept.clear();
            return if self.bad >= BAD { Step::Over("The iPhone's video can't be decrypted.".into()) } else { Step::Took };
        };
        self.bad = 0;
        match taken.map(age) {
            Some(a) if a > STALL => self.stall(true, &mut sink),
            Some(a) if a < NOW && self.stalled => {
                (self.stalled, self.steady) = (false, 0);
                self.live.stalled.store(false, SeqCst);
                // a new beginning: the picture from before the stall is not the screen of now for a moment longer
                if let Some(s) = sink.as_deref_mut().filter(|_| !self.paused && !self.lost) {
                    s.on_link(Link::Up);
                }
            }
            // the screen moves, and nobody knows how long ago
            _ => self.steady = 0,
        }
        let Some(c) = &self.config else { return Step::Took };
        // what waits for a picture after an input must not take one from before it. Never backwards, for recordings
        let on = taken.filter(|t| age(*t) > LATE).map_or(at, |t| t.max(self.stamp + 1).min(at));
        self.stamp = on;
        let data = if c.nal_len_size == 4 { &self.body[..h.payload_size as usize] } else { &self.scratch[..] };
        let size = self.live.size.load(Relaxed);
        let mut rec = FrameRecord { seq: self.seq, bytes: data.len() as u32, width: (size >> 16) as u16, height: size as u16, t_last_byte: on, t_frame_complete: on, t_annexb: qpc(), ..Default::default() };
        self.seq += 1;
        if nals.keyframe {
            rec.flags |= FR_IDR;
            self.live.whole.fetch_add(1, Relaxed);
        }
        if let Some(t) = taken {
            rec.flags |= FR_PHONE_TIME;
            rec.phone_pts_qpc = t;
            let us = ticks_to_us(at as i64 - t as i64).max(1.0) as u64;
            let old = self.live.age_us.load(Relaxed);
            self.live.age_us.store(if old == 0 { us } else { (old * 15 + us) / 16 }, Relaxed);
        }
        self.live.pictures.fetch_add(1, Relaxed);
        self.live.picture.store(at, Relaxed);
        if let Some(s) = sink {
            if self.lost && nals.keyframe {
                self.lost = false;
                s.on_link(Link::Up);
                if self.stalled {
                    s.on_stall(true);
                }
                s.on_params(&c.annexb);
            }
            if !self.lost {
                s.on_picture_nals(data, &self.starts, &mut rec);
            }
        }
        self.kept.add(data, &rec);
        Step::Took
    }

    fn format(&mut self, h: &Header, mut sink: Option<&mut dyn FrameSink>) -> Step {
        let p = &self.body[..h.payload_size as usize];
        let c = match mirror::parse_codec_payload(p) {
            Ok(c) if c.codec == Codec::H264 => c,
            // this receiver doesn't offer HEVC, but iOS 27 betas were seen to insist on it
            Ok(_) => return Step::Over(HEVC.into()),
            Err(_) if p.is_empty() => return Step::Over(HEVC.into()),
            Err(e) => {
                tracing::warn!("wireless: {e}");
                return Step::Took;
            }
        };
        let f = h.format();
        let pack = |w: u32, h: u32| w << 16 | h;
        self.live.size.store(pack(f.width, f.height), Relaxed);
        if f.source_width.min(f.source_height) > 0 {
            self.live.screen.store(pack(f.source_width, f.source_height), Relaxed);
        }
        self.config = Some(c);
        if h.pausing() != self.paused {
            self.paused = h.pausing();
            self.live.paused.store(if self.paused { qpc() } else { 0 }, Relaxed);
            if let Some(s) = sink.as_deref_mut() {
                self.tell_link(s);
            }
        }
        if let Some(s) = sink {
            self.tell_format(s);
        }
        Step::Took
    }
}

const HEVC: &str = "The iPhone sends its screen in a format (HEVC) that wireless mirroring here can't read. Use the cable.";

#[derive(Default)]
enum Place {
    #[default]
    Nowhere,
    /// The session's thread put it down for the reader.
    Offered(Box<Mirror>),
    WithReader,
    Returned(Box<Mirror>),
    /// It ended in the reader's hands.
    Over(String),
}

/// Where a stream changes hands between the session's thread and the reader.
#[derive(Default)]
pub struct Hub {
    place: Mutex<Place>,
    moved: Condvar,
    wanted: AtomicBool,
    /// Held by the one stream that is served. A phone that comes back at once brings the next while the last is still
    /// with the reader, and `place` is only enough for one.
    turn: Mutex<()>,
}

impl Hub {
    fn put(&self, p: Place) {
        *self.place.lock().unwrap_or_else(|e| e.into_inner()) = p;
        self.moved.notify_all();
    }

    /// Runs on the session's thread until the stream ends. Says why it did.
    pub fn serve(&self, mut m: Box<Mirror>) -> String {
        // short: the last one's session was ended before this one began
        let _turn = self.turn.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if self.wanted.load(SeqCst) {
                self.put(Place::Offered(m));
                let mut g = self.place.lock().unwrap_or_else(|e| e.into_inner());
                m = loop {
                    match std::mem::take(&mut *g) {
                        Place::Returned(m) => break m,
                        Place::Over(why) => return why,
                        // the reader left without it
                        Place::Offered(m) if !self.wanted.load(SeqCst) => break m,
                        other => *g = other,
                    }
                    g = self.moved.wait_timeout(g, Duration::from_millis(50)).unwrap_or_else(|e| e.into_inner()).0;
                };
            }
            if let Step::Over(why) = m.step(None) {
                return why;
            }
        }
    }

    /// The reader's side, until `stop`. `idle` runs between packets and while nothing is there.
    pub fn read(&self, stop: &AtomicBool, sink: &mut dyn FrameSink, idle: &mut dyn FnMut(&mut dyn FrameSink)) {
        self.wanted.store(true, SeqCst);
        while !stop.load(Relaxed) {
            idle(sink);
            let Some(mut m) = self.take(Duration::from_millis(50)) else { continue };
            m.greet(sink);
            loop {
                if stop.load(Relaxed) {
                    // first, or the session's thread offers it again
                    self.wanted.store(false, SeqCst);
                    self.put(Place::Returned(m));
                    return;
                }
                let r = m.step(Some(sink));
                idle(sink);
                if let Step::Over(why) = r {
                    sink.on_link(Link::Down(&why));
                    self.put(Place::Over(why));
                    break;
                }
            }
        }
        self.wanted.store(false, SeqCst);
        self.moved.notify_all();
    }

    fn take(&self, most: Duration) -> Option<Box<Mirror>> {
        let end = Instant::now() + most;
        let mut g = self.place.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            match std::mem::take(&mut *g) {
                Place::Offered(m) => {
                    *g = Place::WithReader;
                    return Some(m);
                }
                other => *g = other,
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            g = self.moved.wait_timeout(g, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(idr: bool) -> FrameRecord {
        FrameRecord { flags: if idr { FR_IDR } else { 0 }, ..Default::default() }
    }

    #[test]
    fn kept_pictures_start_with_a_whole_one() {
        let mut k = Kept::default();
        k.add(&[1], &rec(false));
        assert!(k.ends.is_empty());
        k.add(&[2, 2], &rec(true));
        k.add(&[3], &rec(false));
        assert_eq!((k.bytes.as_slice(), k.ends.len()), (&[2u8, 2, 3][..], 2));
        k.add(&[4], &rec(true));
        assert_eq!(k.bytes, [4]);
        (0..KEEP_PICTURES).for_each(|_| k.add(&[5], &rec(false)));
        assert!(!k.whole && k.bytes.is_empty(), "too many: better none than a part");
        k.add(&[5], &rec(false));
        assert!(k.bytes.is_empty());
    }

    #[test]
    fn phone_time() {
        let l = Live::default();
        assert_eq!(l.to_qpc(5), None);
        l.offset.store(4_000_000, Relaxed);
        let sent = crate::protocol::timing::now_us() + 4_000_000 - 30_000;
        for epoch in [0, NTP_UNIX_US] {
            let t = l.to_qpc(sent - epoch).unwrap();
            let age = winbase::qpc::ticks_to_us(qpc() as i64 - t as i64);
            assert!((30_000.0..60_000.0).contains(&age), "{age}");
        }
        assert_eq!(l.to_qpc(i64::MIN), None);
        assert_eq!(l.to_qpc(sent - 3_600_000_000), None);
    }
}
