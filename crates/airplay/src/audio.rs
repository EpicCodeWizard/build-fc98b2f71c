//! The phone's sound while it mirrors: RTP over UDP, AES-128-CBC per packet (whole blocks, the rest
//! in the clear), AAC-ELD, or ALAC when an app sends music that way. It comes out as PCM the moment
//! it arrives: a gap is skipped, a packet that comes after a newer one is dropped.

use std::collections::VecDeque;
use std::ptr::NonNull;
use std::sync::Mutex;

use aes::Aes128;
use aes::cipher::{BlockDecryptMut, KeyIvInit, block_padding::NoPadding};
use capture::valeria::packets::AudioFormat;

pub const RATE: u32 = 44100;
const CHANNELS: usize = 2;
/// The most samples per channel one packet decodes to.
const MOST: usize = 4096;
/// Packets kept for a reader that is slow or not there: about 3 s.
const KEPT: usize = 280;

/// What [`Packet::pcm`] is, as the recorder wants it.
pub fn format() -> AudioFormat {
    AudioFormat { rate: RATE as f64, format: u32::from_be_bytes(*b"lpcm"), flags: 0xc, bytes_per_frame: 4, channels: 2, bits: 16 }
}

/// Interleaved stereo s16.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Packet {
    pub pcm: Vec<i16>,
    /// QPC of its arrival.
    pub at: u64,
    /// QPC of when the phone captured it, once its clock is known.
    pub captured: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    Pcm,
    Alac,
    AacLc,
    AacEld,
}

impl Codec {
    /// `ct` and `spf` of a type 96 SETUP. None: one we can't decode.
    pub fn from_setup(ct: Option<i128>, spf: Option<i128>) -> Option<Codec> {
        let (c, frames) = match ct? {
            1 => (Codec::Pcm, 352),
            2 => (Codec::Alac, 352),
            4 => (Codec::AacLc, 1024),
            8 => (Codec::AacEld, 480),
            _ => return None,
        };
        spf.is_none_or(|n| n == frames).then_some(c)
    }
}

#[repr(C)]
struct Aacd {
    _p: [u8; 0],
}

unsafe extern "C" {
    fn aacd_open(asc: *const u8, len: i32, rate: i32) -> *mut Aacd;
    fn aacd_decode(d: *mut Aacd, au: *const u8, size: i32, out: *mut i16, max: i32) -> i32;
    fn aacd_close(d: *mut Aacd);
}

struct Aac(NonNull<Aacd>);

// SAFETY: a libavcodec context is tied to no thread
unsafe impl Send for Aac {}

impl Aac {
    fn open(asc: &[u8]) -> Result<Aac, String> {
        // SAFETY: the config is copied during the call
        let p = unsafe { aacd_open(asc.as_ptr(), asc.len() as i32, RATE as i32) };
        NonNull::new(p).map(Aac).ok_or_else(|| "this build has no AAC decoder, so the phone's sound is left out".into())
    }
}

impl Drop for Aac {
    fn drop(&mut self) {
        // SAFETY: opened by `open`, closed once
        unsafe { aacd_close(self.0.as_ptr()) }
    }
}

enum Inner {
    Pcm,
    Alac(Box<alac::Decoder>),
    Aac(Aac),
}

struct Decoder {
    inner: Inner,
    out: Vec<i16>,
}

impl Decoder {
    fn new(c: Codec) -> Result<Decoder, String> {
        let inner = match c {
            Codec::Pcm => Inner::Pcm,
            Codec::Alac => {
                // frame length, version, bits, pb, mb, kb, channels, max run, max bytes, bit rate, rate
                let info = alac::StreamInfo::from_sdp_format_parameters(&format!("352 0 16 40 10 14 2 255 0 0 {RATE}")).map_err(|e| format!("ALAC: {e:?}"))?;
                Inner::Alac(Box::new(alac::Decoder::new(info)))
            }
            // the AudioSpecificConfigs of 44.1 kHz stereo, ELD with 480 samples per frame
            Codec::AacLc => Inner::Aac(Aac::open(&[0x12, 0x10])?),
            Codec::AacEld => Inner::Aac(Aac::open(&[0xf8, 0xe8, 0x50, 0x00])?),
        };
        Ok(Decoder { inner, out: vec![0; MOST * CHANNELS] })
    }

    fn decode(&mut self, b: &[u8]) -> Result<&[i16], ()> {
        let n = match &mut self.inner {
            Inner::Pcm => {
                let n = (b.len() / 4 * 2).min(self.out.len());
                self.out.iter_mut().zip(b.chunks_exact(2)).take(n).for_each(|(o, b)| *o = i16::from_be_bytes([b[0], b[1]]));
                n
            }
            Inner::Alac(d) => d.decode_packet(b, &mut self.out).map_err(|_| ())?.len(),
            Inner::Aac(d) => {
                // SAFETY: `out` has room for MOST samples of two channels, and `b` is only read
                let r = unsafe { aacd_decode(d.0.as_ptr(), b.as_ptr(), b.len() as i32, self.out.as_mut_ptr(), MOST as i32) };
                usize::try_from(r).map_err(|_| ())? * CHANNELS
            }
        };
        Ok(&self.out[..n])
    }
}

/// Sent before the phone has settled its clock.
const EMPTY: [u8; 4] = [0x00, 0x68, 0x34, 0x00];

fn cbc(key: &[u8; 16], iv: &[u8; 16], b: &mut [u8]) {
    let n = b.len() / 16 * 16;
    let _ = cbc::Decryptor::<Aes128>::new(key.into(), iv.into()).decrypt_padded_mut::<NoPadding>(&mut b[..n]);
}

/// One type 96 stream: order, decrypt, decode.
pub struct Stream {
    key: [u8; 16],
    iv: [u8; 16],
    dec: Decoder,
    next: Option<u16>,
    /// A FLUSH's sequence number: what is before it is stale.
    from: Option<u16>,
}

fn ahead(a: u16, b: u16) -> i16 {
    a.wrapping_sub(b) as i16
}

impl Stream {
    pub fn new(key: [u8; 16], iv: [u8; 16], codec: Codec) -> Result<Stream, String> {
        Ok(Stream { key, iv, dec: Decoder::new(codec)?, next: None, from: None })
    }

    /// One packet, decrypted in place: its RTP time and its samples, if it is the next or newer.
    pub fn packet(&mut self, d: &mut [u8]) -> Option<(u32, &[i16])> {
        if d.len() <= 12 || d[0] >> 6 != 2 || d[1] & 0x7f != 0x60 {
            return None;
        }
        let seq = u16::from_be_bytes([d[2], d[3]]);
        let ts = u32::from_be_bytes([d[4], d[5], d[6], d[7]]);
        if self.from.is_some_and(|f| ahead(seq, f) < 0) || self.next.is_some_and(|n| ahead(seq, n) < 0) {
            return None;
        }
        self.from = None;
        self.next = Some(seq.wrapping_add(1));
        let b = &mut d[12..];
        if b == EMPTY {
            return None;
        }
        cbc(&self.key, &self.iv, b);
        self.dec.decode(b).ok().filter(|p| !p.is_empty()).map(|p| (ts, p))
    }

    pub fn flush(&mut self, seq: u16) {
        (self.from, self.next) = (Some(seq), None);
    }
}

/// `seq=1234;rtptime=5678` from FLUSH's `RTP-Info`.
pub fn flush_seq(h: &str) -> Option<u16> {
    h.split(';').find_map(|p| p.trim().strip_prefix("seq=")).and_then(|s| s.trim().parse().ok())
}

/// A control packet that ties RTP time to the phone's clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sync {
    pub ntp: u64,
    /// The RTP time being sent at `ntp`.
    pub rtp: u32,
}

pub fn parse_sync(p: &[u8]) -> Option<Sync> {
    if p.len() < 20 || p[1] & 0x7f != 0x54 {
        return None;
    }
    Some(Sync { ntp: u64::from_be_bytes(p[8..16].try_into().ok()?), rtp: u32::from_be_bytes(p[16..20].try_into().ok()?) })
}

/// Decoded sound on its way to whoever wants it. The oldest goes first when nobody does.
#[derive(Default)]
pub struct Sound {
    q: Mutex<(VecDeque<Packet>, Vec<Vec<i16>>)>,
}

impl Sound {
    pub fn push(&self, pcm: &[i16], at: u64, captured: Option<u64>) {
        let mut g = self.q.lock().unwrap_or_else(|e| e.into_inner());
        let (q, spare) = &mut *g;
        let mut b = if q.len() >= KEPT { q.pop_front().map(|p| p.pcm) } else { spare.pop() }.unwrap_or_default();
        b.clear();
        b.extend_from_slice(pcm);
        q.push_back(Packet { pcm: b, at, captured });
    }

    pub fn pop(&self) -> Option<Packet> {
        self.q.lock().unwrap_or_else(|e| e.into_inner()).0.pop_front()
    }

    /// Gives a packet's buffer back.
    pub fn recycle(&self, p: Packet) {
        let mut g = self.q.lock().unwrap_or_else(|e| e.into_inner());
        if g.1.len() < 8 {
            g.1.push(p.pcm);
        }
    }

    pub fn clear(&self) {
        self.q.lock().unwrap_or_else(|e| e.into_inner()).0.clear();
    }
}

/// The phone's side, for tests.
#[doc(hidden)]
pub fn encrypt(key: &[u8; 16], iv: &[u8; 16], b: &mut [u8]) {
    use aes::cipher::BlockEncryptMut;
    let n = b.len() / 16 * 16;
    let _ = cbc::Encryptor::<Aes128>::new(key.into(), iv.into()).encrypt_padded_mut::<NoPadding>(&mut b[..n], n);
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 16] = [0x11; 16];
    const IV: [u8; 16] = [0x22; 16];

    fn rtp(seq: u16, payload: &[u8]) -> Vec<u8> {
        let mut d = vec![0x80, 0x60];
        d.extend_from_slice(&seq.to_be_bytes());
        d.extend_from_slice(&(seq as u32 * 480).to_be_bytes());
        d.extend_from_slice(&[0; 4]);
        let mut p = payload.to_vec();
        encrypt(&KEY, &IV, &mut p);
        d.extend(p);
        d
    }

    fn pcm(seq: u16) -> Vec<u8> {
        rtp(seq, &(0..36).flat_map(|_| (seq as i16).to_be_bytes()).collect::<Vec<_>>())
    }

    #[test]
    fn order_gaps_copies_and_flush() {
        let mut s = Stream::new(KEY, IV, Codec::Pcm).unwrap();
        let hear = |s: &mut Stream, n: u16| s.packet(&mut pcm(n)).map(|(ts, p)| (ts, p.len(), p[35]));
        assert_eq!(hear(&mut s, 65534), Some((65534 * 480, 36, -2)));
        assert_eq!(hear(&mut s, 65534), None, "a copy");
        assert!(hear(&mut s, 1).is_some(), "past the wrap and a gap");
        assert_eq!(hear(&mut s, 0), None, "late");
        s.flush(20);
        assert_eq!(hear(&mut s, 19), None);
        assert!(hear(&mut s, 21).is_some() && hear(&mut s, 22).is_some());
        assert!(s.packet(&mut rtp(23, &[])).is_none());
        let mut marker = rtp(24, &[]);
        marker.extend(EMPTY);
        assert!(s.packet(&mut marker).is_none());
        assert_eq!((flush_seq("rtptime=6; seq=7"), flush_seq("seq=x")), (Some(7), None));
    }

    #[test]
    fn queue_keeps_the_newest() {
        let s = Sound::default();
        (0..KEPT as u64 + 5).for_each(|i| s.push(&[i as i16; 4], i, None));
        assert_eq!(s.pop().unwrap().at, 5);
        assert_eq!(std::iter::from_fn(|| s.pop()).count(), KEPT - 1);
    }

    #[test]
    fn formats() {
        assert_eq!(Codec::from_setup(Some(8), Some(480)), Some(Codec::AacEld));
        assert_eq!(Codec::from_setup(Some(8), Some(512)), None);
        assert_eq!(Codec::from_setup(Some(2), None), Some(Codec::Alac));
        assert_eq!(Codec::from_setup(Some(3), None), None);
        assert!(format().is_s16());
    }

    /// 30 access units of a 1 kHz tone, each with a big-endian u16 length in front, encoded once
    /// with another library.
    #[test]
    fn eld_tone() {
        let Ok(mut s) = Stream::new(KEY, IV, Codec::AacEld) else {
            eprintln!("skipped: libavcodec was built without --enable-decoder=aac");
            return;
        };
        let mut b = &include_bytes!("../tests/data/tone_eld.bin")[..];
        let (mut n, mut got) = (0u16, Vec::new());
        while b.len() > 2 {
            let len = u16::from_be_bytes([b[0], b[1]]) as usize;
            let mut p = rtp(n, &b[2..2 + len]);
            let (_, pcm) = s.packet(&mut p).expect("one frame in, one frame out");
            assert_eq!(pcm.len(), 960);
            got.extend_from_slice(pcm);
            b = &b[2 + len..];
            n += 1;
        }
        // past the encoder's and the decoder's start: 1 kHz crosses zero 2000 times a second
        let left: Vec<i16> = got[960 * 5..].iter().step_by(2).copied().collect();
        let peak = left.iter().map(|v| v.unsigned_abs()).max().unwrap();
        let crossings = left.windows(2).filter(|w| (w[0] < 0) != (w[1] < 0)).count();
        let per_second = crossings as f64 * RATE as f64 / left.len() as f64;
        assert!((6000..12000).contains(&peak) && (per_second - 2000.0).abs() < 40.0, "peak {peak}, {per_second} crossings");
    }

    #[test]
    fn junk_is_no_panic() {
        let mut r = crate::fuzz::Rng(3);
        let mut all: Vec<Stream> = [Codec::Pcm, Codec::Alac, Codec::AacEld, Codec::AacLc].into_iter().filter_map(|c| Stream::new(KEY, IV, c).ok()).collect();
        for i in 0..4000u32 {
            for s in &mut all {
                let _ = s.packet(&mut rtp(i as u16, &r.bytes(400)));
                let mut any = r.bytes(60);
                let _ = s.packet(&mut any);
                let _ = parse_sync(&any);
            }
        }
    }
}
