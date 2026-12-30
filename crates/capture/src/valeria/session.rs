//! Valeria session: bulk-IN bytes to Annex-B pictures plus every reply the device expects.
//! Packets reassemble in place in a mirrored ring; one split by a short read goes via scratch.

use super::packets::*;
use crate::arena::Arena;
use crate::frame::*;
use crate::ingest::FrameSink;
use crate::log::{Ev, EvSrc, hot_event};
use crate::qpc::{freq, qpc};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

pub trait ReplySink {
    /// Queues one host->device packet. Must not block for long.
    fn send(&mut self, p: &[u8]) -> bool;
}

const MAX_PACKET: usize = 16 << 20; // sanity bound (an IDR is ~0.1-2 MB)
const MAX_WINDOWS: u32 = 64; // outstanding reads (power of two)

#[derive(Default)]
pub struct ValeriaStats {
    pub bytes_in: AtomicU64,
    pub reads: AtomicU64,
    pub short_reads: AtomicU64,
    pub packets: AtomicU64,
    pub feeds: AtomicU64,
    pub empty_feeds: AtomicU64,
    pub eats: AtomicU64,
    pub syncs: AtomicU64,
    pub needs: AtomicU64,
    pub pings: AtomicU64,
    pub pictures: AtomicU64,
    pub idrs: AtomicU64,
    pub skipped_before_idr: AtomicU64,
    pub split_copies: AtomicU64,
    pub unknown: AtomicU64,
    pub errors: AtomicU64,
    pub reply_failures: AtomicU64,
    pub fmt_w: AtomicU32,
    pub fmt_h: AtomicU32,
    last_status_qpc: AtomicU64,
    last_status_pics: AtomicU64,
    last_status_bytes: AtomicU64,
}

impl ValeriaStats {
    pub fn status(&self) -> String {
        let now = qpc();
        let pics = self.pictures.load(Relaxed);
        let bytes = self.bytes_in.load(Relaxed);
        let last = self.last_status_qpc.load(Relaxed);
        let dt = if last != 0 {
            (now - last) as f64 / freq() as f64
        } else {
            0.0
        };
        let mut s = String::new();
        if dt > 0.0 {
            s = format!(
                "in {:.1} fps {:.1} Mbit/s",
                (pics - self.last_status_pics.load(Relaxed)) as f64 / dt,
                (bytes - self.last_status_bytes.load(Relaxed)) as f64 * 8.0 / dt / 1e6
            );
        }
        self.last_status_qpc.store(now, Relaxed);
        self.last_status_pics.store(pics, Relaxed);
        self.last_status_bytes.store(bytes, Relaxed);
        s += &format!(
            " | feeds {} need {} idr {}",
            self.feeds.load(Relaxed),
            self.needs.load(Relaxed),
            self.idrs.load(Relaxed)
        );
        s += &format!(" eat {}", self.eats.load(Relaxed));
        let sc = self.split_copies.load(Relaxed);
        if sc != 0 {
            s += &format!(" splitcopy {sc}");
        }
        let e = self.errors.load(Relaxed);
        if e != 0 {
            s += &format!(" ERR {e}");
        }
        s
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    WaitPing,
    Handshake,
    Streaming,
    Stopping,
    Stopped,
    Failed,
}

#[derive(Clone, Copy, Debug)]
pub struct SessionConfig {
    pub req_width: u32,
    pub req_height: u32,
    pub valeria_flag: bool,
    pub video_only: bool,
    pub ping_a: u32,
}

pub struct Io<'a> {
    pub sink: &'a mut dyn FrameSink,
    pub replies: Option<&'a mut dyn ReplySink>,
}

pub struct ValeriaSession {
    cfg: SessionConfig,
    ring: Arena,
    window_pos: u64,
    parse_pos: u64,
    data_end: u64,
    win_pos: [u64; MAX_WINDOWS as usize],
    win_head: u32,
    win_tail: u32,
    scratch: *mut u8,
    scratch_len: usize,
    scratch_need: usize,
    in_scratch: bool,
    state: State,
    err: String,
    dev_audio_clock: u64,
    dev_video_clock: u64,
    our_audio_clock: u64,
    our_video_clock: u64,
    our_clok_clock: u64,
    hpa1_sent: bool,
    rels_seen: u32,
    stop_deadline: u64,
    need_idr: bool,
    need_owed: bool,
    params_sent: bool,
    seq: u64,
    params: [u8; 1024],
    params_len: usize,
    nal_starts: [u32; 64],
    out: [u8; 512],
    hpd1: [u8; 512],
    hpd1_len: usize,
    stats: std::sync::Arc<ValeriaStats>,
    control: Option<std::sync::Arc<crate::options::Control>>,
}

unsafe impl Send for ValeriaSession {}

impl Drop for ValeriaSession {
    fn drop(&mut self) {
        if !self.scratch.is_null() {
            unsafe {
                let _ = windows::Win32::System::Memory::VirtualFree(
                    self.scratch as _,
                    0,
                    windows::Win32::System::Memory::MEM_RELEASE,
                );
            }
        }
    }
}

impl ValeriaSession {
    pub fn new(cfg: SessionConfig, ring_bytes: usize) -> Result<Self, String> {
        use windows::Win32::System::Memory::*;
        let (ring, info) = Arena::new(ring_bytes).map_err(|e| format!("ring: {e}"))?;
        crate::verbose!("session ring: {info}");
        let scratch = unsafe {
            VirtualAlloc(None, MAX_PACKET, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) as *mut u8
        };
        if scratch.is_null() {
            return Err("scratch buffer allocation failed".into());
        }
        unsafe {
            let mut o = 0;
            while o < MAX_PACKET {
                scratch.add(o).write_volatile(0); // no demand-zero faults on first use
                o += 4096;
            }
            let _ = VirtualLock(scratch as _, MAX_PACKET);
        }
        let mut s = ValeriaSession {
            cfg,
            ring,
            window_pos: 0,
            parse_pos: 0,
            data_end: 0,
            win_pos: [0; MAX_WINDOWS as usize],
            win_head: 0,
            win_tail: 0,
            scratch,
            scratch_len: 0,
            scratch_need: 0,
            in_scratch: false,
            state: State::WaitPing,
            err: String::new(),
            dev_audio_clock: 0,
            dev_video_clock: 0,
            our_audio_clock: 0,
            our_video_clock: 0,
            our_clok_clock: 0,
            hpa1_sent: false,
            rels_seen: 0,
            stop_deadline: 0,
            need_idr: true,
            need_owed: false,
            params_sent: false,
            seq: 0,
            params: [0; 1024],
            params_len: 0,
            nal_starts: [0; 64],
            out: [0; 512],
            hpd1: [0; 512],
            hpd1_len: 0,
            stats: Default::default(),
            control: None,
        };
        // HPD1 once: the requested size, or qvh's 1920x1200 for "native" (the device uses its own)
        let w = if cfg.req_width != 0 {
            cfg.req_width as f64
        } else {
            1920.0
        };
        let h = if cfg.req_height != 0 {
            cfg.req_height as f64
        } else {
            1200.0
        };
        s.hpd1_len = write_hpd1(&mut s.hpd1, w, h, cfg.valeria_flag);
        if s.hpd1_len == 0 {
            return Err("HPD1 does not fit".into());
        }
        Ok(s)
    }

    pub fn set_control(&mut self, c: Option<std::sync::Arc<crate::options::Control>>) {
        self.control = c;
    }

    fn held(&self) -> bool {
        self.control.as_ref().is_some_and(|c| c.hold.load(Relaxed))
    }

    pub fn stats(&self) -> &std::sync::Arc<ValeriaStats> {
        &self.stats
    }
    pub fn state(&self) -> State {
        self.state
    }
    pub fn stopped(&self) -> bool {
        matches!(self.state, State::Stopped | State::Failed)
    }
    pub fn last_error(&self) -> &str {
        &self.err
    }

    pub fn set_display_size(&mut self, w: u32, h: u32) {
        let n = write_hpd1(&mut self.hpd1, w as f64, h as f64, self.cfg.valeria_flag);
        if n != 0 {
            self.hpd1_len = n;
        }
    }

    pub fn reset_for_replay(&mut self) {
        self.window_pos = 0;
        self.parse_pos = 0;
        self.data_end = 0;
        self.need_owed = false;
        self.win_head = 0;
        self.win_tail = 0;
        self.in_scratch = false;
        self.scratch_len = 0;
        self.scratch_need = 0;
        self.state = State::WaitPing;
        self.need_idr = true;
        self.params_sent = false;
        self.rels_seen = 0;
        self.hpa1_sent = false;
    }

    /// Window for the next bulk read, adjacent to the previous one. None if the ring is full.
    pub fn next_read_window(&mut self, size: u32) -> Option<*mut u8> {
        if self.window_pos + size as u64 - self.parse_pos > self.ring.capacity() as u64
            || self.win_head.wrapping_sub(self.win_tail) >= MAX_WINDOWS
        {
            return None;
        }
        let p = self.ring.at(self.window_pos);
        self.win_pos[(self.win_head & (MAX_WINDOWS - 1)) as usize] = self.window_pos;
        self.win_head = self.win_head.wrapping_add(1);
        self.window_pos += size as u64;
        Some(p)
    }

    /// Replay: one recorded transfer per window (rounded to 512), reproducing short reads.
    pub fn on_bulk_in(&mut self, data: &[u8], qpc_done: u64, io: &mut Io) -> bool {
        let win = ((data.len() as u32) + 511) & !511;
        let Some(w) = self.next_read_window(if win != 0 { win } else { 512 }) else {
            self.err = "ring full".into();
            return false;
        };
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), w, data.len()) };
        self.on_read_complete(w, data.len() as u32, qpc_done, io)
    }

    pub fn on_read_complete(
        &mut self,
        window: *mut u8,
        len: u32,
        qpc_done: u64,
        io: &mut Io,
    ) -> bool {
        if self.win_head == self.win_tail
            || self
                .ring
                .at(self.win_pos[(self.win_tail & (MAX_WINDOWS - 1)) as usize])
                != window
        {
            self.err = "read completion out of order".into();
            self.stats.errors.fetch_add(1, Relaxed);
            return false;
        }
        let pos = self.win_pos[(self.win_tail & (MAX_WINDOWS - 1)) as usize];
        self.win_tail = self.win_tail.wrapping_add(1);
        self.stats.reads.fetch_add(1, Relaxed);
        self.stats.bytes_in.fetch_add(len as u64, Relaxed);
        if self.need_owed && self.state == State::Streaming {
            self.pay_need(io); // sound keeps reads coming, so `tick` alone could starve it
        }
        self.feed_bytes(pos, len, qpc_done, io)
    }

    fn copy_to_scratch(&mut self, from: u64, n: usize) {
        unsafe {
            std::ptr::copy_nonoverlapping(self.ring.at(from), self.scratch.add(self.scratch_len), n)
        };
        self.scratch_len += n;
    }

    fn feed_bytes(&mut self, mut start: u64, mut len: u32, qpc_done: u64, io: &mut Io) -> bool {
        if len == 0 {
            return true; // zero-length packet: ends a transfer, carries nothing
        }
        if self.in_scratch {
            // finishing a packet split by a short read; the length itself may still be incomplete
            if self.scratch_need == 0 {
                let h = (len as usize).min(4 - self.scratch_len);
                self.copy_to_scratch(start, h);
                start += h as u64;
                len -= h as u32;
                if self.scratch_len < 4 {
                    return true;
                }
                let plen = unsafe { rd32(std::slice::from_raw_parts(self.scratch, 4)) } as usize;
                if !(8..=MAX_PACKET).contains(&plen) {
                    self.err = format!("bad packet length {plen} across a transfer gap");
                    self.stats.errors.fetch_add(1, Relaxed);
                    return false;
                }
                self.scratch_need = plen;
                self.parse_pos = start;
                self.data_end = start;
                if len == 0 {
                    return true;
                }
            }
            let take = (len as usize).min(self.scratch_need - self.scratch_len);
            self.copy_to_scratch(start, take);
            self.parse_pos = start + take as u64; // consumed into scratch: frees ring capacity
            self.data_end = self.parse_pos;
            if self.scratch_len < self.scratch_need {
                return true;
            }
            self.in_scratch = false;
            let (p, n) = (self.scratch, self.scratch_need);
            if !self.dispatch(p, n, qpc_done, io) {
                return false;
            }
            start += take as u64;
            len -= take as u32;
            self.parse_pos = start;
            self.data_end = start;
            if len == 0 {
                return true;
            }
        }
        if start == self.data_end {
            self.data_end += len as u64; // contiguous with what we have
        } else if self.parse_pos == self.data_end {
            self.parse_pos = start; // previous transfer ended on a packet boundary
            self.data_end = start + len as u64;
        } else {
            let have = (self.data_end - self.parse_pos) as usize;
            if have < 4 {
                self.stats.split_copies.fetch_add(1, Relaxed);
                self.scratch_len = 0;
                self.copy_to_scratch(self.parse_pos, have);
                self.scratch_need = 0;
                self.in_scratch = true;
                self.parse_pos = start;
                self.data_end = start;
                return self.feed_bytes(start, len, qpc_done, io);
            }
            let plen = unsafe { rd32(std::slice::from_raw_parts(self.ring.at(self.parse_pos), 4)) }
                as usize;
            if !(8..=MAX_PACKET).contains(&plen) {
                self.err = format!("bad packet length {plen} across a transfer gap");
                self.stats.errors.fetch_add(1, Relaxed);
                return false;
            }
            self.stats.split_copies.fetch_add(1, Relaxed);
            self.scratch_len = 0;
            self.copy_to_scratch(self.parse_pos, have);
            self.scratch_need = plen;
            self.in_scratch = true;
            self.parse_pos = start;
            self.data_end = start;
            return self.feed_bytes(start, len, qpc_done, io);
        }
        while self.data_end - self.parse_pos >= 4 {
            let p = self.ring.at(self.parse_pos);
            let plen = unsafe { rd32(std::slice::from_raw_parts(p, 4)) } as usize;
            if !(8..=MAX_PACKET).contains(&plen) {
                self.err = format!("bad packet length {plen}");
                self.stats.errors.fetch_add(1, Relaxed);
                hot_event(EvSrc::Ingest, Ev::ProtocolError, plen as u32, 0);
                return false;
            }
            if self.data_end - self.parse_pos < plen as u64 {
                break;
            }
            if !self.dispatch(p, plen, qpc_done, io) {
                return false;
            }
            self.parse_pos += plen as u64;
        }
        true
    }

    fn reply(&mut self, which: ReplyBuf, n: usize, io: &mut Io) {
        let p: &[u8] = match which {
            ReplyBuf::Out => &self.out[..n],
            ReplyBuf::Hpd1 => &self.hpd1[..self.hpd1_len],
        };
        if let Some(r) = io.replies.as_deref_mut()
            && !r.send(p)
        {
            self.stats.reply_failures.fetch_add(1, Relaxed);
            // A lost NEED would stop the stream for good (the phone waits for it): owe it.
            if n == 20 && rd32(&p[16..]) == NEED {
                self.need_owed = true;
            }
        }
    }

    fn send_raw(&mut self, p: &[u8], io: &mut Io) {
        if let Some(r) = io.replies.as_deref_mut()
            && !r.send(p)
        {
            self.stats.reply_failures.fetch_add(1, Relaxed);
        }
    }

    /// TIME answer in QPC ns (macOS uses host uptime), so FEED PTS maps straight to QPC.
    fn host_time_now() -> CmTime {
        let t = qpc();
        let f = freq();
        let ns = (t / f) * 1_000_000_000 + (t % f) * 1_000_000_000 / f;
        CmTime {
            value: ns as i64,
            scale: 1_000_000_000,
            flags: 1,
            epoch: 0,
        }
    }

    fn dispatch(&mut self, p: *mut u8, len: usize, qpc_last_byte: u64, io: &mut Io) -> bool {
        let buf = unsafe { std::slice::from_raw_parts(p as *const u8, len) };
        let Some(pk) = parse_packet(buf) else {
            self.stats.errors.fetch_add(1, Relaxed);
            hot_event(EvSrc::Ingest, Ev::ProtocolError, len as u32, 0);
            return true; // length was sane; skip this packet and keep the stream
        };
        let npk = self.stats.packets.fetch_add(1, Relaxed) + 1;
        if crate::log::verbose() && npk < 40 {
            let kind = match pk.kind {
                Kind::Ping => "PING",
                Kind::Sync => "SYNC",
                Kind::Asyn => "ASYN",
                _ => "RPLY",
            };
            let st = if pk.kind == Kind::Ping {
                String::new()
            } else {
                subtype_name(pk.subtype)
            };
            crate::info!(
                "[usb] {kind} {st} len {} clock 0x{:X} corr 0x{:X}",
                pk.length,
                pk.clock_ref,
                pk.correlation
            );
        }
        match pk.kind {
            Kind::Ping => {
                self.stats.pings.fetch_add(1, Relaxed);
                let n = write_ping(&mut self.out, self.cfg.ping_a);
                self.reply(ReplyBuf::Out, n, io);
                if self.state == State::WaitPing {
                    self.state = State::Handshake;
                    // The device waits for HPD1 before it sends SYNC CWPA (macOS sends it twice).
                    self.reply(ReplyBuf::Hpd1, 0, io);
                    self.reply(ReplyBuf::Hpd1, 0, io);
                }
            }
            Kind::Sync => {
                self.stats.syncs.fetch_add(1, Relaxed);
                let (sub, corr, clock_ref) = (pk.subtype, pk.correlation, pk.clock_ref);
                let pl_off = pk.payload.as_ptr() as usize - p as usize;
                let pl_len = pk.payload.len();
                self.handle_sync(
                    sub,
                    corr,
                    clock_ref,
                    unsafe { std::slice::from_raw_parts(p.add(pl_off), pl_len) },
                    io,
                );
            }
            Kind::Asyn => {
                let pl_off = pk.payload.as_ptr() as usize - p as usize;
                self.handle_asyn(
                    pk.subtype,
                    pk.clock_ref,
                    p,
                    pl_off,
                    pk.payload.len(),
                    qpc_last_byte,
                    io,
                );
            }
            _ => {
                self.stats.unknown.fetch_add(1, Relaxed);
            }
        }
        true
    }

    fn handle_sync(&mut self, sub: u32, corr: u64, clock_ref: u64, payload: &[u8], io: &mut Io) {
        match sub {
            CWPA => {
                if payload.len() >= 8 {
                    self.dev_audio_clock = rd64(payload);
                }
                self.our_audio_clock = self.dev_audio_clock + 1000;
                // qvh/Windows order: HPD1 twice, then the CWPA reply, then HPA1
                self.reply(ReplyBuf::Hpd1, 0, io);
                self.reply(ReplyBuf::Hpd1, 0, io);
                let n = write_rply_clock(&mut self.out, corr, self.our_audio_clock);
                self.reply(ReplyBuf::Out, n, io);
                if !self.cfg.video_only {
                    let mut hpa1 = [0u8; 512];
                    let n = write_hpa1(&mut hpa1, self.dev_audio_clock);
                    if n != 0 {
                        self.send_raw(&hpa1[..n], io);
                        self.hpa1_sent = true;
                    }
                }
            }
            AFMT => {
                let n = write_rply_afmt(&mut self.out, corr);
                self.reply(ReplyBuf::Out, n, io);
                if let Some(f) = parse_asbd(payload) {
                    io.sink.on_audio_format(&f);
                }
            }
            CVRP => {
                if payload.len() >= 8 {
                    self.dev_video_clock = rd64(payload);
                }
                self.our_video_clock = self.dev_video_clock + 0x1000AF;
                // answer first: creating the decoder below takes ~100-200 ms (replying after it cost 207 ms)
                let n = write_asyn(&mut self.out, self.dev_video_clock, NEED);
                self.reply(ReplyBuf::Out, n, io);
                self.stats.needs.fetch_add(1, Relaxed);
                let n = write_rply_clock(&mut self.out, corr, self.our_video_clock);
                self.reply(ReplyBuf::Out, n, io);
                self.state = State::Streaming;
                if payload.len() > 8 {
                    // u64 device video clock, then a dict with the format description
                    if let Some(d) = AtomIter::new(&payload[8..]).next()
                        && d.magic == DICT
                        && let Some(fd) = dict_get_str(d.body, "FormatDescription")
                        && fd.magic == FDSC
                    {
                        self.apply_format(fd.body, io);
                    }
                }
            }
            CLOK => {
                self.our_clok_clock = clock_ref + 0x10000;
                let n = write_rply_clock(&mut self.out, corr, self.our_clok_clock);
                self.reply(ReplyBuf::Out, n, io);
            }
            TIME => {
                let n = write_rply_time(&mut self.out, corr, &Self::host_time_now());
                self.reply(ReplyBuf::Out, n, io);
            }
            SKEW => {
                // No audio clock of our own: report it in step with the device's (48000/48000).
                let n = write_rply_skew(&mut self.out, corr, 48000.0);
                self.reply(ReplyBuf::Out, n, io);
            }
            OG | STOP => {
                // Audio start/stop events; they arrive mid-session too. Never end the session on STOP.
                let n = write_rply_empty(&mut self.out, corr);
                self.reply(ReplyBuf::Out, n, io);
            }
            _ => {
                // Unknown SYNC (e.g. CEPM): answer so the device is never left waiting.
                self.stats.unknown.fetch_add(1, Relaxed);
                hot_event(EvSrc::Ingest, Ev::UnknownPacket, sub, 1);
                let n = write_rply_empty(&mut self.out, corr);
                self.reply(ReplyBuf::Out, n, io);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_asyn(
        &mut self,
        sub: u32,
        clock_ref: u64,
        p: *mut u8,
        pl_off: usize,
        pl_len: usize,
        qpc_last_byte: u64,
        io: &mut Io,
    ) {
        match sub {
            FEED => self.handle_feed(p, pl_off, pl_len, qpc_last_byte, io),
            EAT => {
                self.stats.eats.fetch_add(1, Relaxed);
                let payload = unsafe { std::slice::from_raw_parts(p.add(pl_off), pl_len) };
                if let Some(sb) = parse_sample_buffer(payload)
                    && sb.sdat.len() >= 4
                {
                    io.sink.on_audio_at(&sb.sdat[..sb.sdat.len() & !3], qpc_last_byte);
                }
            }
            RELS => {
                if self.state == State::Streaming && clock_ref == self.our_video_clock {
                    self.state = State::Stopped; // the phone released our video clock: it ended the session
                    return;
                }
                self.rels_seen += 1;
                // the video and the audio clock
                if self.rels_seen >= 2 && self.state == State::Stopping {
                    let n = write_asyn(&mut self.out, 1, HPD0);
                    self.reply(ReplyBuf::Out, n, io);
                    self.state = State::Stopped;
                }
            }
            SPRP | TBAS | SRAT | TJMP => {} // informational
            _ => {
                self.stats.unknown.fetch_add(1, Relaxed);
                hot_event(EvSrc::Ingest, Ev::UnknownPacket, sub, 2);
            }
        }
    }

    fn apply_format(&mut self, fdsc_body: &[u8], io: &mut Io) {
        let Some(f) = parse_fdsc(fdsc_body) else {
            return;
        };
        if f.width != 0 && f.height != 0 {
            if self.stats.fmt_w.load(Relaxed) != f.width
                || self.stats.fmt_h.load(Relaxed) != f.height
            {
                io.sink.on_expected_size(f.width, f.height);
            }
            self.stats.fmt_w.store(f.width, Relaxed);
            self.stats.fmt_h.store(f.height, Relaxed);
        }
        if !f.avcc.is_empty()
            && let Some(ps) = parse_avcc(f.avcc)
        {
            let mut tmp = [0u8; 1024];
            let n = param_sets_to_annexb(&ps, &mut tmp);
            if n != 0 && (n != self.params_len || tmp[..n] != self.params[..n]) {
                self.params[..n].copy_from_slice(&tmp[..n]);
                self.params_len = n;
                self.params_sent = false;
            }
            if ps.length_size != 4 {
                crate::warn!(
                    "avcC NAL length size {} (expected 4): pictures will be dropped",
                    ps.length_size
                );
            }
        }
    }

    fn handle_feed(
        &mut self,
        p: *mut u8,
        pl_off: usize,
        pl_len: usize,
        qpc_last_byte: u64,
        io: &mut Io,
    ) {
        self.stats.feeds.fetch_add(1, Relaxed);
        // Flow control first: the device sends the next frame only after a NEED.
        self.need_owed = true;
        self.pay_need(io);
        if matches!(self.state, State::Stopping | State::Stopped) {
            return;
        }
        let mut r = FrameRecord {
            t_last_byte: qpc_last_byte,
            ..Default::default()
        };
        // Everything read-only first; the in-place rewrite below needs the only live view.
        let (sdat_off, sdat_len, pts) = {
            let payload = unsafe { std::slice::from_raw_parts(p.add(pl_off) as *const u8, pl_len) };
            let Some(sb) = parse_sample_buffer(payload) else {
                self.stats.errors.fetch_add(1, Relaxed);
                hot_event(EvSrc::Ingest, Ev::ProtocolError, 3, 0);
                return;
            };
            if sb.has_fdsc {
                self.apply_format(sb.fdsc_body, io);
            }
            if sb.sdat.is_empty() {
                self.stats.empty_feeds.fetch_add(1, Relaxed);
                return;
            }
            (
                sb.sdat.as_ptr() as usize - p as usize,
                sb.sdat.len(),
                (sb.has_pts && sb.pts.valid()).then_some(sb.pts),
            )
        };
        r.t_frame_complete = qpc();
        let sdat = unsafe { std::slice::from_raw_parts_mut(p.add(sdat_off), sdat_len) };
        let (ok, idr, nals) = avcc_to_annexb_in_place_starts(sdat, &mut self.nal_starts);
        if !ok {
            self.stats.errors.fetch_add(1, Relaxed);
            hot_event(EvSrc::Ingest, Ev::ProtocolError, 4, 0);
            self.need_idr = true;
            return;
        }
        r.t_annexb = qpc();
        if idr {
            self.stats.idrs.fetch_add(1, Relaxed);
            self.need_idr = false;
        }
        if self.need_idr {
            self.stats.skipped_before_idr.fetch_add(1, Relaxed);
            hot_event(EvSrc::Ingest, Ev::DroppedBeforeIdr, 0, 0);
            return;
        }
        if self.params_len != 0 && !self.params_sent {
            io.sink.on_params(&self.params[..self.params_len]);
            self.params_sent = true;
            r.flags |= FR_HAS_PARAMS;
        }
        r.seq = self.seq;
        self.seq += 1;
        r.bytes = sdat_len as u32;
        if idr {
            r.flags |= FR_IDR;
        }
        if let Some(pts) = pts {
            // PTS in our TIME clock (QPC ns) -> QPC ticks. Only trusted if plausible.
            let s = pts.seconds();
            let now_s = qpc_last_byte as f64 / freq() as f64;
            if s > 0.0 && (now_s - s).abs() < 5.0 {
                r.phone_pts_qpc = (s * freq() as f64) as u64;
                r.flags |= FR_PHONE_TIME;
            }
        }
        self.stats.pictures.fetch_add(1, Relaxed);
        let starts: &[u32] = if nals as usize <= self.nal_starts.len() {
            &self.nal_starts[..nals as usize]
        } else {
            &[]
        };
        io.sink.on_picture_nals(sdat, starts, &mut r);
    }

    /// Asks for the next picture, unless the decoder is behind: `tick` and later reads try again.
    fn pay_need(&mut self, io: &mut Io) {
        if !self.need_owed || self.held() {
            return;
        }
        self.need_owed = false;
        let n = write_asyn(&mut self.out, self.dev_video_clock, NEED);
        self.reply(ReplyBuf::Out, n, io);
        self.stats.needs.fetch_add(1, Relaxed);
    }

    pub fn begin_stop(&mut self, io: &mut Io) {
        if self.state == State::Stopping || self.stopped() {
            return;
        }
        if self.hpa1_sent {
            let n = write_asyn(&mut self.out, self.dev_audio_clock, HPA0);
            self.reply(ReplyBuf::Out, n, io);
        }
        let n = write_asyn(&mut self.out, 1, HPD0);
        self.reply(ReplyBuf::Out, n, io);
        self.rels_seen = 0;
        self.state = State::Stopping;
        self.stop_deadline = qpc() + 3 * freq();
    }

    pub fn tick(&mut self, now: u64, io: &mut Io) {
        if self.state == State::Streaming {
            self.pay_need(io);
        }
        if self.state == State::Stopping && now > self.stop_deadline {
            let n = write_asyn(&mut self.out, 1, HPD0);
            self.reply(ReplyBuf::Out, n, io);
            self.state = State::Stopped;
        }
    }
}

#[derive(Clone, Copy)]
enum ReplyBuf {
    Out,
    Hpd1,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::options::{Control, Options};
    use std::sync::Arc;

    #[derive(Default)]
    struct Got(Vec<Vec<u8>>);
    impl FrameSink for Got {
        fn on_params(&mut self, _: &[u8]) {}
        fn on_picture(&mut self, b: &[u8], _: &mut FrameRecord) {
            self.0.push(b.to_vec());
        }
        fn on_expected_size(&mut self, _: u32, _: u32) {}
    }
    #[derive(Default)]
    struct Sent(Vec<Vec<u8>>);
    impl ReplySink for Sent {
        fn send(&mut self, p: &[u8]) -> bool {
            self.0.push(p.to_vec());
            true
        }
    }
    impl Sent {
        fn needs(&self) -> usize {
            self.0.iter().filter(|p| p.len() == 20 && rd32(&p[16..]) == NEED).count()
        }
    }

    fn atom(magic: u32, body: &[u8]) -> Vec<u8> {
        [&(8 + body.len() as u32).to_le_bytes()[..], &magic.to_le_bytes(), body].concat()
    }
    fn sync(sub: u32) -> Vec<u8> {
        let b = [&7u64.to_le_bytes()[..], &sub.to_le_bytes(), &9u64.to_le_bytes(), &5u64.to_le_bytes()].concat();
        atom(SYNC, &b)
    }
    fn feed(nal: &[u8]) -> Vec<u8> {
        let data = [&(nal.len() as u32).to_be_bytes()[..], nal].concat();
        let sbuf = atom(SBUF, &atom(SDAT, &data));
        atom(ASYN, &[&7u64.to_le_bytes()[..], &FEED.to_le_bytes(), &sbuf].concat())
    }
    fn start() -> Vec<Vec<u8>> {
        vec![atom(PING, &[0; 8]), sync(CWPA), sync(CVRP)]
    }
    fn session() -> ValeriaSession {
        ValeriaSession::new(Options::default().session_config(), 1 << 20).unwrap()
    }

    #[test]
    fn a_decoder_that_is_behind_holds_back_the_need() {
        let (mut s, mut got, mut sent) = (session(), Got::default(), Sent::default());
        let c = Arc::new(Control::default());
        s.set_control(Some(c.clone()));
        let mut io = Io { sink: &mut got, replies: Some(&mut sent) };
        for p in start() {
            assert!(s.on_bulk_in(&p, qpc(), &mut io));
        }
        assert!(s.on_bulk_in(&feed(&[0x65, 1]), qpc(), &mut io));
        c.hold.store(true, Relaxed);
        assert!(s.on_bulk_in(&feed(&[0x41, 2]), qpc(), &mut io));
        s.tick(qpc(), &mut io);
        assert_eq!((got.0.len(), sent.needs()), (2, 2), "the start and the first picture");
        c.hold.store(false, Relaxed);
        let mut io = Io { sink: &mut got, replies: Some(&mut sent) };
        s.tick(qpc(), &mut io);
        s.tick(qpc(), &mut io);
        assert_eq!(sent.needs(), 3);
        assert_eq!(got.0, [[0, 0, 0, 1, 0x65, 1], [0, 0, 0, 1, 0x41, 2]]);
    }

    #[test]
    fn broken_input_never_panics() {
        let good: Vec<u8> = [start().concat(), feed(&[0x65; 700]), feed(&[0x41; 90]), sync(AFMT), sync(TIME)].concat();
        let mut x = 5u32;
        let mut rnd = move || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x
        };
        let mut s = session();
        for round in 0..4000 {
            s.reset_for_replay();
            let mut b = good.clone();
            for _ in 0..round % 6 {
                let i = rnd() as usize % b.len();
                b[i] = rnd() as u8;
            }
            b.truncate(b.len() - (round % 3) * (rnd() as usize % 300));
            let (mut got, mut sent) = (Got::default(), Sent::default());
            let mut io = Io { sink: &mut got, replies: Some(&mut sent) };
            let mut rest = &b[..];
            while !rest.is_empty() {
                let n = (1 + rnd() as usize % 900).min(rest.len());
                if !s.on_bulk_in(&rest[..n], qpc(), &mut io) {
                    break;
                }
                rest = &rest[n..];
            }
        }
    }
}
