//! MP4 writer. While recording the file is a fragmented MP4, readable up to the last fragment if
//! this process dies. [`Mp4::finish`] turns it into a plain one: the fragments become the inside
//! of one big `mdat`, with an ordinary index behind it.

use std::io::{Result, Seek, SeekFrom, Write};

pub const VIDEO_SCALE: u32 = 90_000;
/// AAC-LC samples per packet.
pub const PACKET: u32 = 1024;

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct VideoFormat {
    /// Without start codes.
    pub sps: Vec<u8>,
    /// More than one may be in use.
    pub pps: Vec<Vec<u8>>,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct SoundFormat {
    pub rate: u32,
    pub channels: u32,
}

#[derive(Clone, Copy)]
struct Sample {
    size: u32,
    /// In the track's time scale.
    length: u32,
    whole: bool,
}

struct Chunk {
    at: u64,
    samples: u32,
    format: u32,
}

#[derive(Default)]
struct Track {
    samples: Vec<Sample>,
    chunks: Vec<Chunk>,
    /// `samples[written..]` are still in `data`.
    written: usize,
    data: Vec<u8>,
    /// Time of `samples[written]`, and after the last sample.
    base: u64,
    end: u64,
}

impl Track {
    fn push(&mut self, size: usize, length: u32, whole: bool) {
        self.samples.push(Sample { size: size as u32, length, whole });
        self.end += length as u64;
    }
}

pub struct Mp4<W> {
    w: W,
    at: u64,
    fragments: u32,
    formats: Vec<VideoFormat>,
    sound: Option<SoundFormat>,
    video: Track,
    audio: Track,
}

/// Where the 16-byte box stands that `finish` turns into the head of the big `mdat`.
const HOLE: u64 = 32;

impl<W: Write + Seek> Mp4<W> {
    pub fn new(w: W, format: VideoFormat, sound: Option<SoundFormat>) -> Result<Self> {
        let mut m =
            Mp4 { w, at: 0, fragments: 0, formats: vec![format], sound, video: Track::default(), audio: Track::default() };
        let mut b = Vec::new();
        put(&mut b, b"ftyp", |b| {
            b.extend(b"isom\0\0\x02\0isomiso5iso6mp41");
        });
        debug_assert_eq!(b.len() as u64, HOLE);
        put(&mut b, b"free", |b| b.extend([0; 8]));
        m.index(&mut b, false);
        m.write(&b)?;
        Ok(m)
    }

    fn write(&mut self, b: &[u8]) -> Result<()> {
        self.w.write_all(b)?;
        self.at += b.len() as u64;
        Ok(())
    }

    pub fn format(&self) -> &VideoFormat {
        self.formats.last().expect("one from the start")
    }

    pub fn first_format(&self) -> bool {
        self.formats.len() == 1
    }

    /// Pictures from here on are described by `f`.
    pub fn set_format(&mut self, f: VideoFormat) -> Result<()> {
        self.flush()?;
        self.formats.push(f);
        Ok(())
    }

    /// One picture, its NAL units without start codes, and how long it stays.
    pub fn picture(&mut self, nals: &[&[u8]], length: u32, whole: bool) {
        let mut size = 0;
        for n in nals {
            self.video.data.extend((n.len() as u32).to_be_bytes());
            self.video.data.extend(*n);
            size += 4 + n.len();
        }
        self.video.push(size, length, whole);
    }

    /// One AAC packet of [`PACKET`] samples.
    pub fn sound(&mut self, packet: &[u8]) {
        self.audio.data.extend(packet);
        self.audio.push(packet.len(), PACKET, true);
    }

    /// Time after the last picture, in [`VIDEO_SCALE`].
    pub fn video_end(&self) -> u64 {
        self.video.end
    }

    /// Time held in memory, in [`VIDEO_SCALE`].
    pub fn unwritten(&self) -> u64 {
        self.video.end - self.video.base
    }

    /// Fragments on the disk.
    pub fn written(&self) -> u32 {
        self.fragments
    }

    /// How large the file would be if it ended now, or a little less.
    pub fn bytes(&self) -> u64 {
        let index = (self.video.samples.len() + self.audio.samples.len()) * 16 + (self.video.chunks.len() + self.audio.chunks.len()) * 20;
        self.at + (self.video.data.len() + self.audio.data.len() + index) as u64
    }

    /// Writes what is in memory as one fragment.
    pub fn flush(&mut self) -> Result<()> {
        let empty = |t: &Track| t.written == t.samples.len();
        if empty(&self.video) && empty(&self.audio) {
            return Ok(());
        }
        let format = self.formats.len() as u32;
        let mut b = Vec::new();
        let mut patch = Vec::new();
        put(&mut b, b"moof", |b| {
            full(b, b"mfhd", 0, 0, |b| u32s(b, &[self.fragments + 1]));
            for (id, t) in [(1, &self.video), (2, &self.audio)] {
                let new = &t.samples[t.written..];
                if new.is_empty() {
                    continue;
                }
                put(b, b"traf", |b| {
                    full(b, b"tfhd", 0, 0x02_0000, |b| u32s(b, &[id])); // offsets count from the moof
                    full(b, b"tfdt", 1, 0, |b| b.extend(t.base.to_be_bytes()));
                    full(b, b"trun", 0, 0x701, |b| {
                        u32s(b, &[new.len() as u32]);
                        patch.push(b.len());
                        u32s(b, &[0]);
                        for s in new {
                            u32s(b, &[s.length, s.size, if s.whole { 0x0200_0000 } else { 0x0101_0000 }]);
                        }
                    });
                });
            }
        });
        let head = b.len() + 8;
        let mut offset = head;
        let mut patch = patch.into_iter();
        for (t, format) in [(&mut self.video, format), (&mut self.audio, 1)] {
            if t.written == t.samples.len() {
                continue;
            }
            let p = patch.next().expect("one per traf");
            b[p..p + 4].copy_from_slice(&(offset as u32).to_be_bytes());
            t.chunks.push(Chunk {
                at: self.at + offset as u64,
                samples: (t.samples.len() - t.written) as u32,
                format,
            });
            offset += t.data.len();
        }
        u32s(&mut b, &[(8 + offset - head) as u32]);
        b.extend(b"mdat");
        self.write(&b)?;
        for v in [true, false] {
            let t = if v { &mut self.video } else { &mut self.audio };
            let data = std::mem::take(&mut t.data);
            (t.written, t.base) = (t.samples.len(), t.end);
            self.write(&data)?;
            let t = if v { &mut self.video } else { &mut self.audio };
            t.data = data;
            t.data.clear();
        }
        self.w.flush()?;
        // only now there is something that plays
        self.fragments += 1;
        Ok(())
    }

    /// Nothing from `seconds` on stays: neither in the index nor as bytes in the file. The last picture is shown until then.
    /// Only [`Mp4::finish`] may follow. False: no picture is left.
    pub fn cut(&mut self, seconds: f64) -> Result<bool> {
        let rate = self.sound.map_or(1, |s| s.rate);
        let size = |v: &[Sample]| v.iter().map(|s| s.size as usize).sum::<usize>();
        let mut gone = Vec::new();
        for (t, end, sound) in [(&mut self.video, (seconds * VIDEO_SCALE as f64) as u64, false), (&mut self.audio, (seconds * rate as f64) as u64, true)] {
            // a packet of sound can't be shortened, a picture can
            let (mut keep, mut at) = (0, 0);
            for s in &t.samples {
                let over = if sound { at + s.length as u64 > end } else { at >= end };
                if over {
                    break;
                }
                (keep, at) = (keep + 1, at + s.length as u64);
            }
            // of what is still in memory
            t.data.truncate(size(&t.samples[t.written.min(keep)..keep]));
            // and of what is on the disk
            let mut first = 0;
            for c in &mut t.chunks {
                let of_it = &t.samples[first..first + c.samples as usize];
                let stay = keep.saturating_sub(first).min(of_it.len());
                if stay < of_it.len() {
                    gone.push((c.at + size(&of_it[..stay]) as u64, size(&of_it[stay..])));
                }
                first += of_it.len();
                c.samples = stay as u32;
            }
            t.chunks.retain(|c| c.samples > 0);
            t.samples.truncate(keep);
            t.written = t.written.min(keep);
            if let Some(s) = t.samples.last_mut().filter(|_| !sound && at > end) {
                s.length -= (at - end) as u32;
                at = end;
            }
            t.end = at;
            t.base = t.end - t.samples[t.written..].iter().map(|s| s.length as u64).sum::<u64>();
        }
        for (at, mut n) in gone {
            self.w.seek(SeekFrom::Start(at))?;
            while n > 0 {
                let k = n.min(4096);
                self.w.write_all(&[0; 4096][..k])?;
                n -= k;
            }
        }
        self.w.seek(SeekFrom::Start(self.at))?;
        self.w.flush()?;
        Ok(!self.video.samples.is_empty())
    }

    /// Writes the index and closes the file.
    pub fn finish(mut self) -> Result<W> {
        self.flush()?;
        let inside = self.at - HOLE;
        let mut b = Vec::new();
        self.index(&mut b, true);
        self.write(&b)?;
        self.w.flush()?;
        // last: until this lands, the file still reads as a fragmented one
        let mut head = Vec::new();
        u32s(&mut head, &[1]);
        head.extend(b"mdat");
        head.extend(inside.to_be_bytes());
        self.w.seek(SeekFrom::Start(HOLE))?;
        self.w.write_all(&head)?;
        self.w.flush()?;
        Ok(self.w)
    }

    /// The `moov`: with every sample, or empty with the promise of fragments.
    fn index(&self, b: &mut Vec<u8>, complete: bool) {
        let ms = |t: &Track, scale: u32| t.end * 1000 / scale as u64;
        let video_ms = ms(&self.video, VIDEO_SCALE);
        let audio_ms = self.sound.map_or(0, |s| ms(&self.audio, s.rate));
        let size = self.formats[0].clone();
        put(b, b"moov", |b| {
            full(b, b"mvhd", 1, 0, |b| {
                b.extend([0; 16]);
                u32s(b, &[1000]);
                b.extend(video_ms.max(audio_ms).to_be_bytes());
                u32s(b, &[0x1_0000, 0x100_0000, 0, 0]);
                matrix(b);
                b.extend([0; 24]);
                u32s(b, &[3]);
            });
            track(b, 1, video_ms, Some((size.width, size.height)), |b| {
                media(b, VIDEO_SCALE, self.video.end, b"vide", |b| {
                    full(b, b"vmhd", 0, 1, |b| b.extend([0; 8]));
                    table(b, &self.video, complete, |b| {
                        let n = if complete { self.formats.len() } else { 1 };
                        u32s(b, &[n as u32]);
                        self.formats[..n].iter().for_each(|f| avc1(b, f));
                    });
                });
            });
            if let Some(s) = self.sound {
                track(b, 2, audio_ms, None, |b| {
                    media(b, s.rate, self.audio.end, b"soun", |b| {
                        full(b, b"smhd", 0, 0, |b| b.extend([0; 4]));
                        table(b, &self.audio, complete, |b| {
                            u32s(b, &[1]);
                            mp4a(b, s);
                        });
                    });
                });
            }
            if !complete {
                put(b, b"mvex", |b| {
                    for id in 1..=1 + self.sound.is_some() as u32 {
                        full(b, b"trex", 0, 0, |b| u32s(b, &[id, 1, 0, 0, 0]));
                    }
                });
            }
        });
    }
}

fn put(b: &mut Vec<u8>, kind: &[u8; 4], f: impl FnOnce(&mut Vec<u8>)) {
    let at = b.len();
    b.extend([0; 4]);
    b.extend(kind);
    f(b);
    let n = (b.len() - at) as u32;
    b[at..at + 4].copy_from_slice(&n.to_be_bytes());
}

fn full(b: &mut Vec<u8>, kind: &[u8; 4], version: u8, flags: u32, f: impl FnOnce(&mut Vec<u8>)) {
    put(b, kind, |b| {
        u32s(b, &[(version as u32) << 24 | flags]);
        f(b);
    });
}

fn u32s(b: &mut Vec<u8>, v: &[u32]) {
    v.iter().for_each(|x| b.extend(x.to_be_bytes()));
}

fn u16s(b: &mut Vec<u8>, v: &[u16]) {
    v.iter().for_each(|x| b.extend(x.to_be_bytes()));
}

fn matrix(b: &mut Vec<u8>) {
    u32s(b, &[0x1_0000, 0, 0, 0, 0x1_0000, 0, 0, 0, 0x4000_0000]);
}

fn track(b: &mut Vec<u8>, id: u32, ms: u64, size: Option<(u32, u32)>, f: impl FnOnce(&mut Vec<u8>)) {
    put(b, b"trak", |b| {
        full(b, b"tkhd", 1, 3, |b| {
            b.extend([0; 16]);
            u32s(b, &[id, 0]);
            b.extend(ms.to_be_bytes());
            b.extend([0; 12]);
            u16s(b, &[if size.is_none() { 0x100 } else { 0 }, 0]);
            matrix(b);
            let (w, h) = size.unwrap_or_default();
            u32s(b, &[w << 16, h << 16]);
        });
        f(b);
    });
}

fn media(b: &mut Vec<u8>, scale: u32, length: u64, kind: &[u8; 4], f: impl FnOnce(&mut Vec<u8>)) {
    put(b, b"mdia", |b| {
        full(b, b"mdhd", 1, 0, |b| {
            b.extend([0; 16]);
            u32s(b, &[scale]);
            b.extend(length.to_be_bytes());
            u16s(b, &[0x55c4, 0]); // language: undetermined
        });
        full(b, b"hdlr", 0, 0, |b| {
            u32s(b, &[0]);
            b.extend(kind);
            b.extend([0; 13]);
        });
        put(b, b"minf", |b| {
            f(b);
            put(b, b"dinf", |b| {
                full(b, b"dref", 0, 0, |b| {
                    u32s(b, &[1]);
                    full(b, b"url ", 0, 1, |_| ());
                })
            });
        });
    });
}

fn table(b: &mut Vec<u8>, t: &Track, complete: bool, formats: impl FnOnce(&mut Vec<u8>)) {
    let (samples, chunks) = if complete { (&t.samples[..], &t.chunks[..]) } else { (&[][..], &[][..]) };
    let count = |b: &mut Vec<u8>, at: usize, n: u32| b[at..at + 4].copy_from_slice(&n.to_be_bytes());
    put(b, b"stbl", |b| {
        full(b, b"stsd", 0, 0, formats);
        full(b, b"stts", 0, 0, |b| {
            let at = b.len();
            u32s(b, &[0]);
            let mut n = 0;
            for run in samples.chunk_by(|a, b| a.length == b.length) {
                u32s(b, &[run.len() as u32, run[0].length]);
                n += 1;
            }
            count(b, at, n);
        });
        if samples.iter().any(|s| !s.whole) {
            full(b, b"stss", 0, 0, |b| {
                let at = b.len();
                u32s(b, &[0]);
                let mut n = 0;
                for (i, _) in samples.iter().enumerate().filter(|(_, s)| s.whole) {
                    u32s(b, &[i as u32 + 1]);
                    n += 1;
                }
                count(b, at, n);
            });
        }
        full(b, b"stsc", 0, 0, |b| {
            let at = b.len();
            u32s(b, &[0]);
            let (mut n, mut last) = (0, None);
            for (i, c) in chunks.iter().enumerate() {
                if last != Some((c.samples, c.format)) {
                    u32s(b, &[i as u32 + 1, c.samples, c.format]);
                    n += 1;
                }
                last = Some((c.samples, c.format));
            }
            count(b, at, n);
        });
        full(b, b"stsz", 0, 0, |b| {
            u32s(b, &[0, samples.len() as u32]);
            samples.iter().for_each(|s| u32s(b, &[s.size]));
        });
        full(b, b"co64", 0, 0, |b| {
            u32s(b, &[chunks.len() as u32]);
            chunks.iter().for_each(|c| b.extend(c.at.to_be_bytes()));
        });
    });
}

fn avc1(b: &mut Vec<u8>, f: &VideoFormat) {
    put(b, b"avc1", |b| {
        b.extend([0; 6]);
        u16s(b, &[1]);
        b.extend([0; 16]);
        u16s(b, &[f.width as u16, f.height as u16]);
        u32s(b, &[0x48_0000, 0x48_0000, 0]);
        u16s(b, &[1]);
        b.extend([0; 32]);
        u16s(b, &[24, 0xffff]);
        put(b, b"avcC", |b| avcc(b, f));
    });
}

fn avcc(b: &mut Vec<u8>, f: &VideoFormat) {
    let id = |i: usize| f.sps.get(i).copied().unwrap_or(0);
    b.extend([1, id(1), id(2), id(3), 0xff, 0xe1]);
    u16s(b, &[f.sps.len() as u16]);
    b.extend(&f.sps);
    b.push(f.pps.len() as u8);
    for p in &f.pps {
        u16s(b, &[p.len() as u16]);
        b.extend(p);
    }
    if matches!(id(1), 100 | 110 | 122 | 144) {
        b.extend([0xfd, 0xf8, 0xf8, 0]); // 4:2:0, 8 bit: all the decoder takes
    }
}

fn mp4a(b: &mut Vec<u8>, s: SoundFormat) {
    put(b, b"mp4a", |b| {
        b.extend([0; 6]);
        u16s(b, &[1]);
        b.extend([0; 8]);
        u16s(b, &[s.channels as u16, 16, 0, 0]);
        u32s(b, &[s.rate << 16]);
        full(b, b"esds", 0, 0, |b| {
            let rate = match s.rate {
                44_100 => 4u16,
                _ => 3, // 48 kHz
            };
            let asc = (2 << 11 | rate << 7 | (s.channels as u16) << 3).to_be_bytes();
            // ES, decoder config (AAC, audio stream), its AudioSpecificConfig, sync layer
            b.extend([3, 25, 0, 2, 0, 4, 17, 0x40, 0x15, 0, 0, 0]);
            u32s(b, &[BITRATE, BITRATE]);
            b.extend([5, 2, asc[0], asc[1], 6, 1, 2]);
        });
    });
}

pub const BITRATE: u32 = 128_000;

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::Cursor;

    /// `(kind, body)` of each box in `b`. Panics on anything that does not add up.
    pub fn boxes(b: &[u8]) -> Vec<(String, &[u8])> {
        let (mut v, mut o) = (Vec::new(), 0);
        while o < b.len() {
            let n = u32::from_be_bytes(b[o..o + 4].try_into().unwrap()) as usize;
            let kind = String::from_utf8(b[o + 4..o + 8].to_vec()).unwrap();
            let (n, head) = if n == 1 { (u64::from_be_bytes(b[o + 8..o + 16].try_into().unwrap()) as usize, 16) } else { (n, 8) };
            assert!(n >= head && o + n <= b.len(), "{kind} of {n} at {o}");
            v.push((kind, &b[o + head..o + n]));
            o += n;
        }
        v
    }

    pub fn find<'a>(b: &'a [u8], path: &[&str]) -> &'a [u8] {
        path.iter().fold(b, |b, k| boxes(b).into_iter().find(|(n, _)| n == k).unwrap_or_else(|| panic!("no {k}")).1)
    }

    fn be(b: &[u8], o: usize) -> u32 {
        u32::from_be_bytes(b[o..o + 4].try_into().unwrap())
    }

    fn sample() -> VideoFormat {
        VideoFormat { sps: vec![0x27, 100, 0, 51, 1], pps: vec![vec![0x28, 2], vec![0x28, 3]], width: 64, height: 128 }
    }

    fn write(finish: bool) -> Vec<u8> {
        let mut m = Mp4::new(Cursor::new(Vec::new()), sample(), Some(SoundFormat { rate: 48_000, channels: 2 })).unwrap();
        m.picture(&[&[0x65, 1, 2, 3]], 1500, true);
        m.picture(&[&[0x41, 9], &[0x41, 8]], 90_000, false);
        m.sound(&[1; 10]);
        m.flush().unwrap();
        m.set_format(VideoFormat { width: 128, height: 64, ..sample() }).unwrap();
        m.picture(&[&[0x65, 7]], 3000, true);
        m.flush().unwrap();
        m.flush().unwrap();
        if finish { m.finish().unwrap().into_inner() } else { m.w.into_inner() }
    }

    /// Cut inside what is on the disk, and inside what is not. The dropped bytes are gone from the file, too.
    #[test]
    fn what_is_cut_is_nowhere_in_the_file() {
        for flushed in [true, false] {
            let mut m = Mp4::new(Cursor::new(Vec::new()), sample(), Some(SoundFormat { rate: 48_000, channels: 2 })).unwrap();
            for i in 0..4u8 {
                m.picture(&[&[0x65, 0xa0 + i, 0xa0 + i, 0xa0 + i, 0xa0 + i]], 45_000, true);
                (0..20).for_each(|_| m.sound(&[0xc0 + i; 9]));
                if flushed || i < 1 {
                    m.flush().unwrap();
                }
            }
            // in the middle of the second picture
            assert!(m.cut(0.75).unwrap());
            assert!(m.video.end == 67_500 && m.audio.end <= 36_000 && m.audio.end + 1024 > 36_000);
            let b = m.finish().unwrap().into_inner();
            let has = |v: u8, n: usize| b.windows(n).any(|w| w.iter().all(|x| *x == v));
            assert!(has(0xa0, 4) && has(0xa1, 4) && !has(0xa2, 3) && !has(0xa3, 3), "pictures, {flushed}");
            assert!(has(0xc0, 9) && has(0xc1, 9) && !has(0xc2, 3) && !has(0xc3, 3), "sound, {flushed}");
            let stbl = find(&b, &["moov", "trak", "mdia", "minf", "stbl"]);
            let (n, at) = (be(find(stbl, &["stsz"]), 8), find(stbl, &["co64"]));
            assert_eq!(n, 2);
            let last = u64::from_be_bytes(at[at.len() - 8..].try_into().unwrap()) as usize;
            assert!(b[last..].starts_with(&[0, 0, 0, 5, 0x65]), "the index points at a picture");
        }
        let mut m = Mp4::new(Cursor::new(Vec::new()), sample(), None).unwrap();
        m.picture(&[&[0x65, 1]], 9000, true);
        assert!(!m.cut(0.0).unwrap());
    }

    #[test]
    fn an_unfinished_file_is_a_fragmented_mp4() {
        let b = write(false);
        let kinds: Vec<_> = boxes(&b).into_iter().map(|x| x.0).collect();
        assert_eq!(kinds, ["ftyp", "free", "moov", "moof", "mdat", "moof", "mdat"]);
        find(&b, &["moov", "mvex", "trex"]);
        let trun = find(&b, &["moof", "traf", "trun"]);
        assert_eq!((be(trun, 4), be(trun, 12), be(trun, 16)), (2, 1500, 8));
    }

    #[test]
    fn a_finished_file_finds_every_sample() {
        let b = write(true);
        let kinds: Vec<_> = boxes(&b).into_iter().map(|x| x.0).collect();
        assert_eq!(kinds, ["ftyp", "mdat", "moov"]);
        let traks: Vec<_> = boxes(find(&b, &["moov"])).into_iter().filter(|x| x.0 == "trak").map(|x| x.1).collect();
        let stbl = find(traks[0], &["mdia", "minf", "stbl"]);
        let (co, sz, sc) = (find(stbl, &["co64"]), find(stbl, &["stsz"]), find(stbl, &["stsc"]));
        assert_eq!((be(co, 4), be(sz, 8), be(sc, 4)), (2, 3, 2));
        assert_eq!(&b[be(co, 12) as usize..][..8], [0, 0, 0, 4, 0x65, 1, 2, 3]);
        assert_eq!(&b[be(co, 20) as usize..][..6], [0, 0, 0, 2, 0x65, 7]);
        // the second chunk uses the second description
        assert_eq!((be(sc, 20), be(sc, 28)), (2, 2));
        assert_eq!(be(find(stbl, &["stsd"]), 4), 2);
        let sound = find(traks[1], &["mdia", "minf", "stbl", "co64"]);
        assert_eq!(&b[be(sound, 12) as usize..][..10], [1; 10]);
        assert_eq!(find(traks[0], &["tkhd"])[88..], [0, 64, 0, 0, 0, 128, 0, 0]);
    }
}
