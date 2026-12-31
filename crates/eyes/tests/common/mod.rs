//! A tiny H.264 encoder: whole pictures of one grey level with an optional spot, and pictures
//! that repeat the one before.

#![allow(dead_code)] // each test file uses its own part

pub const W: usize = 160;
pub const H: usize = 320;
pub const MBS: usize = W / 16 * H / 16;

#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    n: u32,
}

impl Bits {
    fn u(&mut self, bits: u32, v: u32) -> &mut Self {
        for i in (0..bits).rev() {
            if self.n.is_multiple_of(8) {
                self.out.push(0);
            }
            *self.out.last_mut().unwrap() |= ((v >> i & 1) as u8) << (7 - self.n % 8);
            self.n += 1;
        }
        self
    }
    fn ue(&mut self, v: u32) -> &mut Self {
        let len = 32 - (v + 1).leading_zeros();
        self.u(len - 1, 0).u(len, v + 1)
    }
    fn end(&mut self) -> &mut Self {
        self.u(1, 1);
        self.n = self.n.div_ceil(8) * 8;
        self
    }
}

fn nal(head: u8, b: &Bits, out: &mut Vec<u8>) {
    out.extend([0, 0, 0, 1, head]);
    let mut zeros = 0;
    for &x in &b.out {
        if zeros >= 2 && x <= 3 {
            out.push(3);
            zeros = 0;
        }
        zeros = if x == 0 { zeros + 1 } else { 0 };
        out.push(x);
    }
}

#[derive(Default)]
pub struct Stream {
    pub data: Vec<u8>,
    frame_num: u32,
    idr: u32,
}

impl Stream {
    /// A whole picture with these pixels, `W` x `H`.
    pub fn drawn(&mut self, luma: impl Fn(usize, usize) -> u8) -> &mut Self {
        self.start(|mb, b| {
            let (x, y) = (mb % (W / 16) * 16, mb / (W / 16) * 16);
            b.out.extend((0..256).map(|i| luma(x + i % 16, y + i / 16)));
        })
    }

    /// A whole picture of luma `level`, with `spot` macroblocks of white in the top left corner.
    pub fn whole(&mut self, level: u8, spot: usize) -> &mut Self {
        self.start(|mb, b| b.out.extend([if mb < spot { 235 } else { level }; 256]))
    }

    fn start(&mut self, luma: impl Fn(usize, &mut Bits)) -> &mut Self {
        let mut b = Bits::default();
        b.u(8, 66).u(8, 0).u(8, 30).ue(0).ue(0).ue(2).ue(1).u(1, 0);
        b.ue(W as u32 / 16 - 1).ue(H as u32 / 16 - 1).u(1, 1).u(1, 1).u(1, 0).u(1, 0).end();
        nal(0x67, &b, &mut self.data);
        let mut b = Bits::default();
        b.ue(0).ue(0).u(2, 0).ue(0).ue(0).ue(0).u(3, 0).ue(0).ue(0).ue(0).u(3, 0b100).end();
        nal(0x68, &b, &mut self.data);
        self.idr ^= 1;
        let mut b = Bits::default();
        b.ue(0).ue(7).ue(0).u(4, 0).ue(self.idr).u(2, 0).ue(0).ue(1);
        for mb in 0..MBS {
            b.ue(25);
            b.n = b.n.div_ceil(8) * 8;
            luma(mb, &mut b);
            b.out.extend([128; 128]);
            b.n += 384 * 8;
        }
        b.end();
        nal(0x65, &b, &mut self.data);
        self.frame_num = 0;
        self
    }

    /// A picture that builds on the one before: macroblocks `from..to` get luma `level`, the others stay.
    pub fn step(&mut self, level: u8, from: usize, to: usize) -> &mut Self {
        self.frame_num = (self.frame_num + 1) % 16;
        let mut b = Bits::default();
        b.ue(0).ue(5).ue(0).u(4, self.frame_num).u(3, 0).ue(0).ue(1);
        for mb in from..to {
            b.ue(if mb == from { from as u32 } else { 0 }).ue(30);
            b.n = b.n.div_ceil(8) * 8;
            b.out.extend([level; 256]);
            b.out.extend([128; 128]);
            b.n += 384 * 8;
        }
        if to < MBS {
            b.ue((MBS - to) as u32);
        }
        b.end();
        nal(0x41, &b, &mut self.data);
        self
    }

    /// `n` pictures that change nothing.
    pub fn same(&mut self, n: usize) -> &mut Self {
        for _ in 0..n {
            self.frame_num = (self.frame_num + 1) % 16;
            let mut b = Bits::default();
            b.ue(0).ue(5).ue(0).u(4, self.frame_num).u(3, 0).ue(0).ue(1).ue(MBS as u32).end();
            nal(0x41, &b, &mut self.data);
        }
        self
    }
}

/// One picture of a video: from and to in seconds, and its brightness, tightly packed.
pub struct Shown {
    pub from: f64,
    pub to: f64,
    pub luma: Vec<u8>,
    pub width: usize,
}

fn be(b: &[u8], o: usize) -> usize {
    u32::from_be_bytes(b[o..o + 4].try_into().unwrap()) as usize
}

fn child<'a>(b: &'a [u8], kind: &str) -> &'a [u8] {
    let mut o = 0;
    while o < b.len() {
        let (n, head) = match be(b, o) {
            1 => (u64::from_be_bytes(b[o + 8..o + 16].try_into().unwrap()) as usize, 16),
            n => (n, 8),
        };
        if &b[o + 4..o + 8] == kind.as_bytes() {
            return &b[o + head..o + n];
        }
        o += n;
    }
    panic!("no {kind}")
}

/// Decodes every picture of a finished MP4, as a player does.
pub fn video(file: &std::path::Path) -> Vec<Shown> {
    use capture::{Codec, DecodeOptions, Decoder};
    let b = std::fs::read(file).unwrap_or_else(|e| panic!("{}: {e}. Its folder is there: {}", file.display(), file.parent().is_some_and(|d| d.is_dir())));
    let stbl = ["moov", "trak", "mdia", "minf", "stbl"].iter().fold(&b[..], |b, k| child(b, k));
    let (sizes, chunks, places, times) = (child(stbl, "stsz"), child(stbl, "stsc"), child(stbl, "co64"), child(stbl, "stts"));
    let entry = &child(stbl, "stsd")[8..];
    let mut d = Decoder::with_extradata(Codec::H264, DecodeOptions::default(), child(&entry[8 + 78..be(entry, 0)], "avcC")).unwrap();
    let mut lengths = (0..be(times, 4)).flat_map(|i| std::iter::repeat_n(be(times, 12 + i * 8), be(times, 8 + i * 8)));
    let (mut n, mut at, mut out) = (0, 0.0, Vec::new());
    for c in 0..be(places, 4) {
        let mut o = u64::from_be_bytes(places[8 + c * 8..16 + c * 8].try_into().unwrap()) as usize;
        let in_it = (0..be(chunks, 4)).rev().find(|i| be(chunks, 8 + i * 12) <= c + 1).map(|i| be(chunks, 12 + i * 12)).unwrap();
        for _ in 0..in_it {
            let size = be(sizes, 12 + n * 4);
            let f = d.decode(&b[o..o + size], 0).unwrap().unwrap();
            assert!(!f.corrupt(), "picture {n} builds on one that is not there");
            let p = f.planes();
            let luma = (0..p.height as usize).flat_map(|r| &p.y[r * p.stride_y..][..p.width as usize]).copied().collect();
            let to = at + lengths.next().unwrap() as f64 / 90_000.0;
            out.push(Shown { from: at, to, luma, width: p.width as usize });
            (n, at, o) = (n + 1, to, o + size);
        }
    }
    assert_eq!(n, be(sizes, 8));
    out
}

/// Decodes what is in a file that is still being written, as far as it is whole. Each picture there has to stand for itself.
#[allow(dead_code)]
pub fn unfinished(b: &[u8]) -> Vec<Vec<u8>> {
    use capture::{Codec, DecodeOptions, Decoder};
    let (mut o, mut extra, mut sizes, mut out) = (0, None, Vec::new(), Vec::new());
    while o + 8 <= b.len() {
        let n = be(b, o);
        let Some(whole) = b.get(o + 8..o + n).filter(|_| n >= 8) else { break };
        match &b[o + 4..o + 8] {
            b"moov" => {
                let stbl = ["trak", "mdia", "minf", "stbl"].iter().fold(whole, |b, k| child(b, k));
                let entry = &child(stbl, "stsd")[8..];
                extra = Some(child(&entry[8 + 78..be(entry, 0)], "avcC").to_vec());
            }
            b"moof" => {
                let run = child(child(whole, "traf"), "trun");
                sizes = (0..be(run, 4)).map(|i| be(run, 16 + i * 12)).collect();
            }
            b"mdat" => {
                let mut at = 0;
                for size in sizes.drain(..) {
                    let mut d = Decoder::with_extradata(Codec::H264, DecodeOptions::default(), extra.as_ref().expect("moov is first")).unwrap();
                    let f = d.decode(&whole[at..at + size], 0).unwrap().unwrap();
                    let p = f.planes();
                    out.push((0..p.height as usize).flat_map(|r| &p.y[r * p.stride_y..][..p.width as usize]).copied().collect());
                    at += size;
                }
            }
            _ => {}
        }
        o += n;
    }
    out
}

pub struct TempDir(pub std::path::PathBuf);

impl TempDir {
    pub fn new(name: &str) -> TempDir {
        let p = std::env::temp_dir().join(format!("iphone-mcp-eyes-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
