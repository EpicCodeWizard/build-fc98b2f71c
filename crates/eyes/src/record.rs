//! The recorder: the phone's own H.264 into an MP4, on a thread of its own so that a slow disk
//! never delays a picture.
//!
//! What the screen shows is written a moment later. When it turns private, that moment is dropped with it, as the
//! private screen may have come up a few pictures before anybody knew. The last picture before it stays until the
//! screen is public again. Everything is judged by the time it came, not by when a busy PC gets to it.

use std::collections::VecDeque;
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::time::Duration;

use phone::{LastPrivate, Limits, Order, Private, Recorded, Sure};

use capture::nal::{NAL_AUD, NAL_PPS, NAL_SPS};
use capture::qpc::{freq, qpc, us_to_ticks};

use crate::aac::Aac;
use crate::film::{Film, Shrinker, Small};
use crate::flow::{age, ticks_to_90k};
use crate::h264::{self, Sps};
pub use crate::mp4::VIDEO_SCALE;
use crate::mp4::{Mp4, SoundFormat, VideoFormat};
use crate::store::Pic;

/// Messages waiting for the disk before the recording gives up: many seconds.
const ROOM: usize = 4096;
/// Sound this far off the clock is put right with silence, or dropped.
const DRIFT_MS: u64 = 200;
/// How long everything waits before it is written. Whoever opens a private screen says so before the phone hears of it,
/// so this is only for one that came by itself.
const LEAD: Duration = Duration::from_millis(400);
const MARGIN: Duration = Duration::from_millis(50);
/// How often the free space is looked at.
const DISK: Duration = Duration::from_secs(1);

pub enum Item {
    /// One of the phone's, maybe renumbered.
    Phone { nals: Vec<Vec<u8>>, at: u64, whole: bool, format: Arc<VideoFormat> },
    /// One to be made whole by us, the `n`th.
    Ours { pic: Arc<Pic>, sps: Sps, at: u64, n: u32, format: Arc<VideoFormat> },
    /// For the film strip.
    Moment(Arc<Pic>, u64),
    /// The same while it waits: whole pictures would be 5 MB each.
    Small(Small, u64),
    /// PCM and the QPC it arrived at.
    Sound(Vec<u8>, u64),
    Stop(u64),
    /// The end at once. [`Tap::cut`] says from where on nothing stays.
    Cut,
}

impl Item {
    fn at(&self) -> u64 {
        match self {
            Item::Phone { at, .. } | Item::Ours { at, .. } | Item::Moment(_, at) | Item::Small(_, at) | Item::Sound(_, at) | Item::Stop(at) => *at,
            Item::Cut => 0,
        }
    }
}

/// Where the capture threads leave copies for the recorder.
pub struct Tap {
    pub tx: SyncSender<Item>,
    /// QPC of time zero.
    pub zero: u64,
    pub audio: bool,
    /// Moments in the film strip. 0: none is made.
    pub film: u8,
    private: Option<LastPrivate>,
    sure: Option<Sure>,
    /// The disk is too slow; nothing more is taken, because pictures need the ones before them.
    full: AtomicBool,
    /// The recording has ended by itself.
    pub over: AtomicBool,
    /// QPC from which on nothing may stay in the file, though it may have been written.
    pub cut: AtomicU64,
    /// QPC at which the phone's pictures stopped coming.
    lost: AtomicU64,
    last_moment: AtomicU64,
    /// One that came too soon after the last. It counts if nothing newer comes.
    late: Mutex<Option<(Arc<Pic>, u64)>>,
}

/// A film strip needs no more than this many moments a second.
const MOMENTS: u64 = 10;

impl Tap {
    pub fn new(o: &Order) -> (Tap, Receiver<Item>) {
        let (tx, rx) = sync_channel(ROOM);
        let flag = || AtomicBool::new(false);
        (Tap { tx, zero: qpc(), audio: o.audio, film: o.film, private: o.private.clone(), sure: o.sure.clone(), full: flag(), over: flag(), cut: AtomicU64::new(u64::MAX), lost: AtomicU64::new(u64::MAX), last_moment: AtomicU64::new(0), late: Mutex::default() }, rx)
    }

    /// The newest private time.
    pub fn private(&self) -> Option<Private> {
        self.private.as_ref().and_then(|p| p())
    }

    /// What came later may not be written yet.
    fn sure(&self) -> u64 {
        self.sure.as_ref().map_or(u64::MAX, |s| s())
    }

    /// There can be private times at all.
    pub fn guarded(&self) -> bool {
        self.private.is_some()
    }

    /// Nobody sees the phone from now on, so the recording ends here.
    pub fn lose(&self) {
        self.lost.fetch_min(qpc(), SeqCst);
    }

    fn cut_from(&self) -> Option<u64> {
        Some(self.cut.load(SeqCst)).filter(|c| *c != u64::MAX)
    }

    fn is_public(&self, i: &Item) -> bool {
        self.private().is_none_or(|p| !p.covers(i.at()))
    }

    pub fn send(&self, i: Item) {
        if !self.full.load(Relaxed) && !self.over.load(Relaxed) && self.tx.try_send(i).is_err() {
            self.full.store(true, Relaxed);
        }
    }

    pub fn pcm(&self, pcm: &[u8], at: u64) {
        if self.audio && self.private().is_none_or(|p| !p.covers(at)) {
            self.send(Item::Sound(pcm.to_vec(), at));
        }
    }

    pub fn moment(&self, pic: &Arc<Pic>, at: u64) {
        let soon = at.saturating_sub(self.last_moment.load(Relaxed)) < freq() / MOMENTS;
        let mut late = self.late.lock().unwrap_or_else(|e| e.into_inner());
        *late = soon.then(|| (pic.clone(), at));
        if !soon {
            self.last_moment.store(at, Relaxed);
            self.send(Item::Moment(pic.clone(), at));
        }
    }

    fn late(&self, before: u64) -> Option<Item> {
        let l = self.late.lock().unwrap_or_else(|e| e.into_inner()).take_if(|l| l.1 < before)?;
        Some(Item::Moment(l.0, l.1))
    }
}

struct Held {
    nals: Vec<Vec<u8>>,
    at: u64,
    whole: bool,
}

struct Sound {
    format: SoundFormat,
    aac: Aac,
    /// Samples given to the encoder.
    fed: u64,
}

struct Recorder<'a> {
    tap: &'a Tap,
    limits: Limits,
    file: Option<BufWriter<File>>,
    mp4: Option<Mp4<BufWriter<File>>>,
    /// The newest picture: how long it stays is known when the next one comes.
    held: Option<Held>,
    sound: Option<Sound>,
    packets: Vec<Vec<u8>>,
    /// Not written yet, in order.
    line: VecDeque<Item>,
    hidden: Vec<(f64, f64)>,
    /// The private time it knows of.
    count: u64,
    /// QPC since when the screen is private.
    since: Option<u64>,
    film: Option<Film>,
    shrinker: Shrinker,
}

type Res<T> = Result<T, String>;

/// A screen may have come up so long before anybody knew.
fn before(at: u64) -> u64 {
    at.saturating_sub(us_to_ticks(LEAD.as_micros() as f64) as u64)
}

fn io(e: std::io::Error) -> String {
    format!("writing the recording failed: {e}")
}

/// Runs until [`Item::Stop`] or a limit. `ready` hears first whether it can record at all.
pub fn run(rx: Receiver<Item>, tap: &Tap, to: &Path, file: File, sound: Option<SoundFormat>, limits: Limits, ready: SyncSender<Res<()>>) -> Res<Recorded> {
    let sound = match sound.map(|format| Aac::new(format).map(|aac| Sound { format, aac, fed: 0 })).transpose() {
        Ok(s) => s,
        Err(e) => {
            let _ = ready.send(Err(format!("Windows has no AAC encoder for the sound ({e}); record without audio")));
            return Err(String::new());
        }
    };
    let _ = ready.send(Ok(()));
    // however it ends, also by a panic: nobody may go on saying that it records
    let _over = Over(tap);
    let mut r = Recorder {
        tap,
        limits,
        file: Some(BufWriter::with_capacity(1 << 20, file)),
        mp4: None,
        held: None,
        sound,
        packets: Vec::new(),
        line: VecDeque::new(),
        hidden: Vec::new(),
        since: None,
        count: 0,
        film: (tap.film > 0).then(|| Film::new(tap.film as usize)),
        shrinker: Shrinker::new(),
    };
    let ended = match r.record(&rx, to) {
        Ok(None) => None,
        Ok(Some(why)) => Some(why),
        // a full disk, say: what was written before is still a video
        Err(e) if r.mp4.as_ref().is_some_and(|m| m.written() > 0) => Some(e),
        Err(e) => return Err(e),
    };
    tap.over.store(true, SeqCst);
    r.finish(to, ended)
}

struct Over<'a>(&'a Tap);

impl Drop for Over<'_> {
    fn drop(&mut self) {
        self.0.over.store(true, SeqCst);
    }
}

impl Recorder<'_> {
    /// Why it ended by itself, if it did.
    fn record(&mut self, rx: &Receiver<Item>, to: &Path) -> Res<Option<String>> {
        let lead = us_to_ticks((LEAD + MARGIN).as_micros() as f64) as u64;
        let mut looked = qpc();
        loop {
            let wait = match self.line.front() {
                Some(i) if i.at() > self.tap.sure() => Duration::from_millis(20),
                Some(i) => (LEAD + MARGIN).saturating_sub(age(i.at())).max(Duration::from_millis(1)),
                None => Duration::from_millis(500),
            };
            let mut next = match rx.recv_timeout(wait) {
                Ok(i) => Some(i),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => unreachable!("the tap has the other end"),
            };
            while let Some(i) = next {
                match i {
                    Item::Stop(at) => {
                        self.late(u64::MAX);
                        let sure = self.tap.sure();
                        self.line.retain(|i| i.at() <= sure);
                        while let Some(i) = self.next() {
                            self.write(i)?;
                        }
                        self.stay(at)?;
                        return Ok(self.tap.full.load(Relaxed).then(|| "The disk was too slow".into()));
                    }
                    Item::Cut => {
                        let at = self.tap.cut.load(SeqCst);
                        self.line.retain(|i| i.at() < at);
                        while let Some(i) = self.next() {
                            self.write(i)?;
                        }
                        self.stay(at)?;
                        return Ok(None);
                    }
                    i => self.wait(i),
                }
                next = rx.try_recv().ok();
            }
            self.late(qpc().saturating_sub(freq() / MOMENTS));
            self.look();
            if self.tap.full.load(Relaxed) {
                return Ok(Some("The disk was too slow".into()));
            }
            let now = qpc();
            let sure = self.tap.sure();
            while self.line.front().is_some_and(|i| i.at() + lead <= now && i.at() <= sure) {
                let Some(i) = self.next() else { break };
                self.write(i)?;
                if self.mp4.as_ref().is_some_and(|m| m.bytes() > self.limits.bytes) {
                    return Ok(Some(format!("The file had reached {} MB, its limit", self.limits.bytes >> 20)));
                }
            }
            // what came before it has been written by then, or nobody has found it fine
            let lost = self.tap.lost.load(SeqCst);
            if lost.saturating_add(lead) <= now {
                self.stay(lost)?;
                return Ok(Some("The phone's picture stopped coming: the cable came out, or the phone or the PC ended the connection".into()));
            }
            let ran = now.saturating_sub(self.tap.zero);
            // everything fine up to the limit has been written, and nothing after it
            if ran >= self.limits.seconds as u64 * freq() + lead {
                self.stay(self.tap.zero + self.limits.seconds as u64 * freq())?;
                return Ok(Some(format!("It had run for {} s, its limit", self.limits.seconds)));
            }
            if now.saturating_sub(looked) >= us_to_ticks(DISK.as_micros() as f64) as u64 {
                looked = now;
                // not into the time of what still waits
                self.quiet(self.line.front().map_or(ran, |i| ran.min(i.at().saturating_sub(self.tap.zero))))?;
                self.flush(0)?;
                if free_space(to).is_some_and(|f| f < self.limits.free) {
                    self.stay(now)?;
                    return Ok(Some(format!("Less than {} MB were left on the disk", self.limits.free >> 20)));
                }
            }
        }
    }

    fn wait(&mut self, i: Item) {
        match i {
            Item::Moment(p, at) => {
                if self.tap.private().is_none_or(|p| !p.covers(at))
                    && let Some(s) = self.shrinker.small(&*p)
                {
                    self.line.push_back(Item::Small(s, at));
                }
            }
            i => self.line.push_back(i),
        }
    }

    fn late(&mut self, before: u64) {
        if let Some(i) = self.tap.late(before) {
            self.wait(i);
        }
    }

    /// The first of the line that may be written. Asked again for each, as the disk may take long over the one before.
    fn next(&mut self) -> Option<Item> {
        self.look();
        self.line.pop_front()
    }

    /// Whether there was a private time since the last look. Nothing that came before its end is written any more.
    fn look(&mut self) {
        let Some(p) = self.tap.private() else { return };
        if p.count != self.count {
            self.count = p.count;
            // one that was over before the start is none of ours
            if p.until.is_none_or(|u| u > self.tap.zero) {
                let from = before(p.from);
                self.since.get_or_insert(self.line.front().map_or(from, |i| i.at().min(from)));
                if let Some(f) = &mut self.film {
                    f.gap();
                }
                self.shrinker.forget();
            }
        }
        let tap = self.tap;
        self.line.retain(|i| tap.is_public(i));
    }

    fn seconds(&self, at: u64) -> f64 {
        at.saturating_sub(self.tap.zero) as f64 / freq() as f64
    }

    fn write(&mut self, i: Item) -> Res<()> {
        if let Item::Phone { at, .. } | Item::Ours { at, .. } = &i
            && let Some(s) = self.since.take_if(|s| *s < *at)
        {
            self.hidden.push((self.seconds(s), self.seconds(*at)));
        }
        match i {
            Item::Phone { nals, at, whole, format } => self.picture(nals, at, whole, &format),
            Item::Ours { pic, sps, at, n, format } => {
                let nal = h264::whole(&sps, &pic.coded(), n).ok_or("a picture did not fit the video")?;
                self.picture(vec![nal], at, true, &format)
            }
            Item::Small(s, at) => {
                let t = self.seconds(at);
                if let Some(f) = &mut self.film {
                    f.add(s, t);
                }
                Ok(())
            }
            Item::Sound(pcm, at) => self.pcm(&pcm, at.saturating_sub(self.tap.zero)),
            Item::Moment(..) | Item::Stop(_) | Item::Cut => Ok(()),
        }
    }

    fn picture(&mut self, nals: Vec<Vec<u8>>, at: u64, whole: bool, format: &VideoFormat) -> Res<()> {
        if self.mp4.is_none() {
            let (true, Some(file)) = (whole, self.file.take()) else { return Ok(()) };
            self.mp4 = Some(Mp4::new(file, format.clone(), self.sound.as_ref().map(|s| s.format)).map_err(io)?);
        }
        // the first one stands for the time before it, too
        let at = self.held.as_ref().map_or(0, |h| ticks_to_90k(at.saturating_sub(self.tap.zero)).max(h.at + 1));
        self.release(at)?;
        let mp4 = self.mp4.as_mut().expect("made above");
        if mp4.format() != format {
            mp4.set_format(format.clone()).map_err(io)?;
        }
        self.held = Some(Held { nals, at, whole });
        self.flush(VIDEO_SCALE as u64)
    }

    /// Writes the held picture, which stayed until `until`.
    fn release(&mut self, until: u64) -> Res<()> {
        let (Some(h), Some(mp4)) = (self.held.take(), self.mp4.as_mut()) else { return Ok(()) };
        // an unfinished file describes only the first format, so later ones travel with the pictures
        let first = mp4.first_format();
        let sets: Vec<Vec<u8>> = if first || !h.whole { Vec::new() } else { std::iter::once(mp4.format().sps.clone()).chain(mp4.format().pps.iter().cloned()).collect() };
        let own = h.nals.iter().filter(|n| !matches!(n[0] & 31, NAL_AUD | NAL_SPS | NAL_PPS));
        let keep: Vec<&[u8]> = sets.iter().chain(own).map(Vec::as_slice).collect();
        mp4.picture(&keep, (until - h.at).min(u32::MAX as u64) as u32, h.whole);
        Ok(())
    }

    /// The last picture stays until `end`, and the sound with it.
    fn stay(&mut self, end: u64) -> Res<()> {
        let end = end.saturating_sub(self.tap.zero);
        let until = ticks_to_90k(end);
        let until = self.held.as_ref().map_or(until, |h| until.max(h.at + 1));
        self.release(until)?;
        self.quiet(end)
    }

    fn pcm(&mut self, pcm: &[u8], ticks: u64) -> Res<()> {
        let Some(s) = &self.sound else { return Ok(()) };
        let frame = s.format.channels as usize * 2;
        let pcm = &pcm[..pcm.len() / frame * frame];
        // it arrived just after its last sample was played
        let end = samples(ticks, s.format.rate);
        let start = end.saturating_sub((pcm.len() / frame) as u64);
        let slack = s.format.rate as u64 * DRIFT_MS / 1000;
        if s.fed > start + slack {
            return Ok(());
        }
        // from the first packet on, only real gaps are filled
        if s.fed == 0 || start > s.fed + slack {
            self.silence(start)?;
        }
        self.feed(pcm)
    }

    /// Keeps the sound track going while the phone sends none.
    fn quiet(&mut self, ticks: u64) -> Res<()> {
        let Some(s) = &self.sound else { return Ok(()) };
        let slack = s.format.rate as u64 * DRIFT_MS / 1000;
        let to = samples(ticks, s.format.rate).saturating_sub(slack);
        if to > s.fed + slack { self.silence(to) } else { Ok(()) }
    }

    fn silence(&mut self, to: u64) -> Res<()> {
        let zeros = [0u8; 4096];
        while let Some(s) = &self.sound
            && s.fed < to
        {
            let frame = s.format.channels as u64 * 2;
            let n = ((to - s.fed) * frame).min(zeros.len() as u64) as usize;
            self.feed(&zeros[..n])?;
        }
        Ok(())
    }

    fn feed(&mut self, pcm: &[u8]) -> Res<()> {
        let Some(s) = &mut self.sound else { return Ok(()) };
        s.fed += (pcm.len() / (s.format.channels as usize * 2)) as u64;
        let packets = &mut self.packets;
        s.aac.encode(pcm, &mut |p| packets.push(p.to_vec())).map_err(|e| format!("encoding the sound failed: {e}"))?;
        self.hand_over();
        Ok(())
    }

    fn hand_over(&mut self) {
        if let Some(mp4) = &mut self.mp4 {
            self.packets.drain(..).for_each(|p| mp4.sound(&p));
        }
    }

    /// Writes a fragment when more than `most` is in memory.
    fn flush(&mut self, most: u64) -> Res<()> {
        match &mut self.mp4 {
            Some(m) if m.unwritten() > most || most == 0 => m.flush().map_err(io),
            _ => Ok(()),
        }
    }

    fn finish(mut self, to: &Path, ended: Option<String>) -> Res<Recorded> {
        // when it broke off, the held one has not been written
        if let Some(at) = self.held.as_ref().map(|h| h.at + 1) {
            self.release(at)?;
        }
        if let Some(s) = &mut self.sound {
            let packets = &mut self.packets;
            s.aac.finish(&mut |p| packets.push(p.to_vec())).map_err(|e| format!("encoding the sound failed: {e}"))?;
            self.hand_over();
        }
        let mut mp4 = self.mp4.take().ok_or("no picture came while recording")?;
        // also when it was stopped in the ordinary way and this came just in time
        let cut = self.tap.cut_from().map(|at| self.seconds(at));
        if let Some(at) = cut {
            if !mp4.cut(at).map_err(io)? {
                return Err("nothing of the recording could stay".into());
            }
            self.hidden.retain(|h| h.0 < at);
            self.hidden.iter_mut().for_each(|h| h.1 = h.1.min(at));
            if let Some(f) = &mut self.film {
                f.cut(at);
            }
        }
        let seconds = mp4.video_end() as f64 / VIDEO_SCALE as f64;
        if let Some(s) = self.since.take() {
            let from = self.seconds(s).min(seconds);
            self.hidden.push((from, seconds));
        }
        let mut done = Recorded { file: to.to_owned(), seconds, hidden: std::mem::take(&mut self.hidden), ended, ..Default::default() };
        // on a full disk the plain form can't be written; the fragments that are there play as well
        let closed = mp4.finish().map_err(io).and_then(|w| w.into_inner().map_err(|e| io(e.into_error()))).and_then(|f| f.sync_all().map_err(io));
        if let Err(e) = closed
            && done.ended.is_none()
        {
            done.ended = Some(e);
        }
        done.strip = self.film.take().and_then(|f| f.strip());
        Ok(done)
    }
}

/// Free for this user on the disk of `file`.
fn free_space(file: &Path) -> Option<u64> {
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let dir = windows::core::HSTRING::from(file.parent()?);
    let mut free = 0;
    // SAFETY: a path that ends in zero, and one u64 to write to
    unsafe { GetDiskFreeSpaceExW(&dir, Some(&mut free), None, None) }.ok()?;
    Some(free)
}

fn samples(ticks: u64, rate: u32) -> u64 {
    (ticks as u128 * rate as u128 / freq() as u128) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The disk takes nothing: a file that is only open for reading.
    #[test]
    fn one_that_fails_early_does_not_say_that_it_records() {
        let to = std::env::temp_dir().join(format!("iphone-mcp-eyes-early-{}.mp4", std::process::id()));
        std::fs::write(&to, []).unwrap();
        let file = File::open(&to).unwrap();
        let (tap, rx) = Tap::new(&Order::default());
        let tap = Arc::new(tap);
        let (t, path) = (tap.clone(), to.clone());
        let run = std::thread::spawn(move || run(rx, &t, &path, file, None, Limits::default(), sync_channel(1).0));
        let format = Arc::new(VideoFormat { sps: vec![0x67, 66, 0, 30], pps: vec![vec![0x68]], width: 16, height: 16 });
        // the second one lets go of the first
        for _ in 0..2 {
            tap.send(Item::Phone { nals: vec![vec![0x65, 1, 2, 3]], at: qpc(), whole: true, format: format.clone() });
            std::thread::sleep(Duration::from_millis(20));
        }
        let end = std::time::Instant::now() + Duration::from_secs(10);
        while !run.is_finished() && std::time::Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(run.is_finished(), "it did not fail");
        let r = run.join().unwrap();
        std::fs::remove_file(&to).unwrap();
        assert!(r.is_err(), "{r:?}");
        assert!(tap.over.load(SeqCst), "it has failed, and still says that it records");
    }

    #[test]
    fn sound_that_is_handed_over_late_is_judged_by_when_it_came() {
        let c = Arc::new(phone::Curtain::default());
        let d = c.clone();
        let (tap, rx) = Tap::new(&Order { audio: true, private: Some(Arc::new(move || d.last())), ..Order::default() });
        let got = || rx.try_iter().count();
        tap.pcm(&[0; 4], qpc());
        assert_eq!(got(), 1);
        c.store(true, SeqCst);
        let came = qpc();
        tap.pcm(&[0; 4], came);
        assert_eq!(got(), 0);
        c.store(false, SeqCst);
        tap.pcm(&[0; 4], came);
        assert_eq!(got(), 0, "it came while the screen was private");
        std::thread::sleep(Duration::from_millis(1));
        tap.pcm(&[0; 4], qpc());
        assert_eq!(got(), 1);
    }

    #[test]
    fn the_disk_says_what_is_free() {
        assert!(free_space(&std::env::temp_dir().join("x")).is_some_and(|f| f > 0));
    }
}
