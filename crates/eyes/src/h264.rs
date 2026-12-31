//! As much of H.264 as it takes to begin a video in the middle of the phone's: a whole picture of our own that is exactly
//! what the phone's decoder holds, and the phone's next pictures renumbered to follow it. Nothing is compressed again.

use capture::Planes;
use capture::nal::{NAL_IDR, NAL_PPS, NAL_SPS, find_start_code};

/// Parameters of our own pictures. No phone was seen to use this number.
const OUR_PPS: u32 = 200;
/// Two whole pictures in a row must not have the same number. Phones count from 0.
const OUR_IDR: u32 = 40_000;

/// NAL units of an Annex B buffer, without start codes.
pub fn units(b: &[u8]) -> impl Iterator<Item = &[u8]> + Clone {
    let mut s = find_start_code(b, 0, b.len());
    std::iter::from_fn(move || {
        while s < b.len() {
            let next = find_start_code(b, s + 3, b.len());
            let mut n = &b[s + 3..next];
            s = next;
            // the first byte of a 4-byte start code; a NAL unit itself never ends in zero
            while let [rest @ .., 0] = n {
                n = rest;
            }
            if !n.is_empty() {
                return Some(n);
            }
        }
        None
    })
}

pub fn nals(b: &[u8]) -> Vec<&[u8]> {
    units(b).collect()
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn u(&mut self, n: u32) -> Option<u32> {
        let mut v = 0u32;
        for _ in 0..n {
            v = v << 1 | (*self.b.get(self.at / 8)? as u32 >> (7 - self.at % 8) & 1);
            self.at += 1;
        }
        Some(v)
    }
    fn flag(&mut self) -> Option<bool> {
        Some(self.u(1)? == 1)
    }
    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while !self.flag()? {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some((1u32 << zeros) - 1 + self.u(zeros)?)
    }
    fn se(&mut self) -> Option<i32> {
        let v = self.ue()? as i64;
        Some(if v % 2 == 1 { (v + 1) / 2 } else { -v / 2 } as i32)
    }
}

#[derive(Default)]
struct Writer {
    b: Vec<u8>,
    /// Bits used in the last byte; 0 or 8 when it is full.
    used: u32,
}

impl Writer {
    fn u(&mut self, n: u32, v: u32) {
        for i in (0..n).rev() {
            if self.used.is_multiple_of(8) {
                self.b.push(0);
                self.used = 0;
            }
            *self.b.last_mut().expect("just pushed") |= ((v >> i & 1) as u8) << (7 - self.used);
            self.used += 1;
        }
    }
    fn ue(&mut self, v: u32) {
        let len = 32 - (v + 1).leading_zeros();
        self.u(len - 1, 0);
        self.u(len, v + 1);
    }
    /// Fills up the byte with zeros.
    fn align(&mut self) {
        self.used = 0;
    }
    fn end(&mut self) {
        self.u(1, 1);
        self.align();
    }
}

/// Without the bytes that keep start codes out of a NAL unit.
fn unescape(b: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(b.len());
    let mut zeros = 0;
    for &x in b {
        if zeros >= 2 && x == 3 {
            zeros = 0;
            continue;
        }
        zeros = if x == 0 { zeros + 1 } else { 0 };
        v.push(x);
    }
    v
}

fn escape(b: &[u8], out: &mut Vec<u8>) {
    out.reserve(b.len() + b.len() / 64);
    let mut zeros = 0;
    for &x in b {
        if zeros >= 2 && x <= 3 {
            out.push(3);
            zeros = 0;
        }
        zeros = if x == 0 { zeros + 1 } else { 0 };
        out.push(x);
    }
}

/// What a sequence parameter set says, as far as it matters here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sps {
    id: u32,
    frame_num_bits: u32,
    /// Bits of the picture order's low part. None: the order follows from the frame number.
    order_bits: Option<u32>,
    /// Earlier pictures a picture can build on.
    refs: u32,
    /// Coded size in macroblocks.
    mbs: (usize, usize),
    /// Pixels cut off left, right, top and bottom.
    pub crop: [usize; 4],
}

impl Sps {
    /// None for what phones don't send: interlaced, not 4:2:0, or more than 8 bits.
    pub fn parse(nal: &[u8]) -> Option<Sps> {
        Self::read(&unescape(nal)).map(|s| s.0)
    }

    /// The same set without the cut, so that a decoder gives whole macroblocks.
    pub fn uncropped(nal: &[u8]) -> Option<Vec<u8>> {
        let b = unescape(nal);
        let (_, at, after) = Self::read(&b)?;
        let mut w = Writer::default();
        let mut r = Reader { b: &b, at: 0 };
        for _ in 0..at {
            w.u(1, r.u(1)?);
        }
        w.u(1, 0);
        // up to the 1 that ends it
        let last = b.iter().rposition(|x| *x != 0)?;
        let end = last * 8 + 8 - b[last].trailing_zeros() as usize;
        r.at = after;
        while r.at < end {
            w.u(1, r.u(1)?);
        }
        let mut out = Vec::new();
        escape(&w.b, &mut out);
        Some(out)
    }

    /// Also where the flag of the cut stands, and what follows the cut.
    fn read(b: &[u8]) -> Option<(Sps, usize, usize)> {
        let mut r = Reader { b, at: 0 };
        if r.u(8)? & 31 != NAL_SPS as u32 {
            return None;
        }
        let profile = r.u(8)?;
        r.u(16)?;
        let id = r.ue()?;
        if matches!(profile, 100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135) {
            if r.ue()? != 1 || r.ue()? != 0 || r.ue()? != 0 || r.flag()? {
                return None;
            }
            if r.flag()? {
                for i in 0..8 {
                    if r.flag()? {
                        let (mut last, mut next) = (8, 8);
                        for _ in 0..if i < 6 { 16 } else { 64 } {
                            if next != 0 {
                                next = (last + r.se()? + 256) % 256;
                            }
                            last = if next == 0 { last } else { next };
                        }
                    }
                }
            }
        }
        let frame_num_bits = r.ue()?.checked_add(4).filter(|n| *n <= 16)?;
        let order_bits = match r.ue()? {
            0 => Some(r.ue()?.checked_add(4).filter(|n| *n <= 16)?),
            2 => None,
            _ => return None,
        };
        let refs = r.ue()?;
        r.flag()?;
        let mbs = (r.ue()? as usize + 1, r.ue()? as usize + 1);
        // 8K and more is no phone
        if mbs.0 > 512 || mbs.1 > 512 || !r.flag()? {
            return None;
        }
        r.flag()?;
        let at = r.at;
        let mut crop = [0; 4];
        if r.flag()? {
            for c in &mut crop {
                *c = r.ue()? as usize * 2;
            }
        }
        if crop[0].checked_add(crop[1])? >= mbs.0 * 16 || crop[2].checked_add(crop[3])? >= mbs.1 * 16 {
            return None;
        }
        Some((Sps { id, frame_num_bits, order_bits, refs, mbs, crop }, at, r.at))
    }

    pub fn coded(&self) -> (usize, usize) {
        (self.mbs.0 * 16, self.mbs.1 * 16)
    }

    /// The picture parameters that [`whole`] uses.
    pub fn our_pps(&self) -> Vec<u8> {
        let mut w = Writer::default();
        w.u(8, 0x68);
        w.ue(OUR_PPS);
        w.ue(self.id);
        w.u(2, 0); // CAVLC, no order in the slice's head
        w.ue(0); // one group of slices
        w.ue(0);
        w.ue(0);
        w.u(3, 0); // no weights
        w.ue(0);
        w.ue(0);
        w.ue(0);
        w.u(3, 0b100); // the slice may switch the smoothing off
        w.end();
        let mut out = Vec::new();
        escape(&w.b, &mut out);
        out
    }
}

/// The parts of a picture parameter set that stand in the way to a slice's list of references.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pps {
    id: u32,
    bottom: bool,
    redundant: bool,
}

impl Pps {
    pub fn parse(nal: &[u8]) -> Option<Pps> {
        let b = unescape(nal);
        let mut r = Reader { b: &b, at: 0 };
        if r.u(8)? & 31 != NAL_PPS as u32 {
            return None;
        }
        let id = r.ue()?;
        r.ue()?;
        r.flag()?;
        let bottom = r.flag()?;
        if r.ue()? != 0 || id == OUR_PPS {
            return None;
        }
        r.ue()?;
        r.ue()?;
        r.u(3)?;
        r.se()?;
        r.se()?;
        r.se()?;
        r.u(2)?;
        Some(Pps { id, bottom, redundant: r.flag()? })
    }
}

/// Where a picture stands in the count of its sequence.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Place {
    frame_num: u32,
    order: u32,
}

/// The parameter sets in use, and whether pictures can be renumbered under them.
#[derive(Clone, Debug, Default)]
pub struct Sets {
    pub sps_nal: Vec<u8>,
    pub pps_nal: Vec<u8>,
    pub sps: Option<Sps>,
    pps: Option<Pps>,
}

impl Sets {
    /// Takes the sets a picture brings along. True when they are new.
    pub fn take<'a>(&mut self, units: impl Iterator<Item = &'a [u8]>) -> bool {
        let mut new = false;
        for n in units {
            if n[0] & 31 == NAL_SPS && self.sps_nal != n {
                (self.sps_nal, self.sps) = (n.to_vec(), Sps::parse(n));
                new = true;
            }
            if n[0] & 31 == NAL_PPS && self.pps_nal != n {
                (self.pps_nal, self.pps) = (n.to_vec(), Pps::parse(n));
                new = true;
            }
        }
        new
    }

    /// Where this picture stands. None: later ones can't be made to follow a picture of ours in its place.
    pub fn place<'a>(&self, units: impl Iterator<Item = &'a [u8]>) -> Option<Place> {
        // with more than one reference, the ones before ours would be missing
        if self.sps?.refs != 1 {
            return None;
        }
        let mut slices = units.filter(|n| (1..=5).contains(&(n[0] & 31)));
        let first = self.head(slices.next()?)?.0;
        slices.all(|n| self.head(n).is_some_and(|h| h.0 == first)).then_some(first)
    }

    /// This picture's count as if `base` had been a whole picture with number 0.
    pub fn follow(&self, units: &[&[u8]], base: Place) -> Option<Vec<Vec<u8>>> {
        units.iter().map(|n| if (1..=5).contains(&(n[0] & 31)) { self.renumber(n, base) } else { Some(n.to_vec()) }).collect()
    }

    fn renumber(&self, nal: &[u8], base: Place) -> Option<Vec<u8>> {
        let sps = self.sps?;
        if nal[0] & 31 == NAL_IDR {
            return None;
        }
        let (place, at) = self.head(nal)?;
        // the head is short; behind it the bytes stay as they are, cut behind one that has no part in an escape
        let cut = (HEAD..nal.len()).find(|&i| nal[i - 1] > 3).unwrap_or(nal.len());
        let mut head = unescape(&nal[..cut]);
        let mut set = |at: usize, bits: u32, v: u32| {
            for i in 0..bits as usize {
                let (byte, shift) = ((at + i) / 8, 7 - (at + i) % 8);
                head[byte] = head[byte] & !(1 << shift) | ((v >> (bits as usize - 1 - i) & 1) as u8) << shift;
            }
        };
        let less = |v: u32, by: u32, bits: u32| v.wrapping_sub(by) & ((1 << bits) - 1);
        set(at, sps.frame_num_bits, less(place.frame_num, base.frame_num, sps.frame_num_bits));
        if let Some(n) = sps.order_bits {
            set(at + sps.frame_num_bits as usize, n, less(place.order, base.order, n));
        }
        let mut out = Vec::with_capacity(nal.len() + 4);
        escape(&head, &mut out);
        out.extend_from_slice(&nal[cut..]);
        Some(out)
    }

    /// The picture's place, and the bit its frame number begins at. None for anything that builds on more than the
    /// picture before it.
    fn head(&self, nal: &[u8]) -> Option<(Place, usize)> {
        let (sps, pps) = (self.sps?, self.pps?);
        let b = unescape(&nal[..nal.len().min(HEAD)]);
        let mut r = Reader { b: &b, at: 0 };
        let first = r.u(8)?;
        // one that nothing builds on would leave the reference behind it
        if first >> 5 & 3 == 0 {
            return None;
        }
        let whole = first & 31 == NAL_IDR as u32;
        r.ue()?;
        let kind = r.ue()? % 5;
        if r.ue()? != pps.id || !matches!(kind, 0 | 2) {
            return None;
        }
        let at = r.at;
        let frame_num = r.u(sps.frame_num_bits)?;
        if whole {
            r.ue()?;
        }
        let order = match sps.order_bits {
            Some(n) => r.u(n)?,
            None => 0,
        };
        if pps.bottom && sps.order_bits.is_some() {
            r.se()?;
        }
        if pps.redundant {
            r.ue()?;
        }
        if kind == 0 {
            if r.flag()? && r.ue()? != 0 {
                return None;
            }
            if r.flag()? {
                loop {
                    match r.ue()? {
                        0 | 1 => r.ue()?,
                        3 => break,
                        _ => return None, // a long-term one
                    };
                }
            }
        }
        Some((Place { frame_num, order }, at))
    }
}

/// Bytes that surely hold all of a slice's head that is read here.
const HEAD: usize = 48;

/// `p`, whole macroblocks in the coded size, as one picture that needs no other, exact to the last bit. `n` counts them.
///
/// A block that its left or upper neighbour already says is written in a few bits, any other one as plain pixels.
pub fn whole(sps: &Sps, p: &Planes, n: u32) -> Option<Vec<u8>> {
    let (w, h) = sps.coded();
    if (p.width as usize, p.height as usize) != (w, h) {
        return None;
    }
    let mut o = Writer { b: Vec::with_capacity(w * h / 2), used: 0 };
    o.u(8, 0x65);
    o.ue(0);
    o.ue(7);
    o.ue(OUR_PPS);
    o.u(sps.frame_num_bits, 0);
    o.ue(OUR_IDR + n % 20_000);
    if let Some(b) = sps.order_bits {
        o.u(b, 0);
    }
    o.u(2, 0);
    o.ue(0);
    o.ue(1); // not smoothed: these are the finished pixels
    // coefficients of the blocks above and to the left choose a code: 16 in plain ones, none in the others
    let mut plain = vec![false; sps.mbs.0];
    let mut left = false;
    let planes = [(p.y, p.stride_y, 16), (p.u, p.stride_u, 8), (p.v, p.stride_v, 8)];
    for my in 0..sps.mbs.1 {
        for (mx, above) in plain.iter_mut().enumerate() {
            let [y, u, v] = planes.map(|(px, stride, n)| Block { px, stride, x: mx * n, y: my * n, n });
            let luma = y.said();
            let chroma = luma.and_then(|_| (0..3).find(|&m| u.is(m) && v.is(m)));
            if let (Some(l), Some(c)) = (luma, chroma) {
                o.ue(1 + [2, 1, 0][l]); // DC, across, down
                o.ue(c as u32);
                o.ue(0);
                let near = [(mx > 0).then_some(left), (my > 0).then_some(*above)];
                if near.contains(&Some(true)) { o.u(6, 0b11) } else { o.u(1, 1) }
                (left, *above) = (false, false);
            } else {
                o.ue(25);
                o.align();
                for b in [y, u, v] {
                    (0..b.n).for_each(|r| o.b.extend_from_slice(b.row(r)));
                }
                (left, *above) = (true, true);
            }
        }
    }
    o.end();
    let mut out = Vec::new();
    escape(&o.b, &mut out);
    Some(out)
}

/// One plane's part of a macroblock, `n` pixels wide and high.
#[derive(Clone, Copy)]
struct Block<'a> {
    px: &'a [u8],
    stride: usize,
    x: usize,
    y: usize,
    n: usize,
}

impl<'a> Block<'a> {
    fn row(&self, r: usize) -> &'a [u8] {
        &self.px[(self.y + r) * self.stride + self.x..][..self.n]
    }
    fn above(&self) -> Option<&'a [u8]> {
        (self.y > 0).then(|| &self.px[(self.y - 1) * self.stride + self.x..][..self.n])
    }
    fn beside(&self, r: usize) -> u8 {
        self.px[(self.y + r) * self.stride + self.x - 1]
    }
    fn said(&self) -> Option<usize> {
        (0..3).find(|&m| self.is(m))
    }

    /// The decoder guesses it right: 0 the mean of the edges, 1 each row from the left, 2 each column from above.
    fn is(&self, mode: usize) -> bool {
        match mode {
            1 => self.x > 0 && (0..self.n).all(|r| self.row(r).iter().all(|&p| p == self.beside(r))),
            2 => self.above().is_some_and(|a| (0..self.n).all(|r| self.row(r) == a)),
            _ if self.n == 16 => {
                let first = self.row(0)[0];
                (0..16).all(|r| self.row(r).iter().all(|&p| p == first)) && first == self.mean(0, 0, 16, true, true)
            }
            // colour has a mean for each quarter
            _ => [(0, 0), (4, 0), (0, 4), (4, 4)].iter().all(|&(x, y)| {
                let m = self.mean(x, y, 4, x == 0 || y > 0 || self.y == 0, y == 0 || x > 0 || self.x == 0);
                (y..y + 4).all(|r| self.row(r)[x..x + 4].iter().all(|&p| p == m))
            }),
        }
    }

    fn mean(&self, x: usize, y: usize, n: usize, left: bool, up: bool) -> u8 {
        let (mut sum, mut of) = (0u32, 0u32);
        if left && self.x > 0 {
            sum += (y..y + n).map(|r| self.beside(r) as u32).sum::<u32>();
            of += n as u32;
        }
        if let Some(a) = self.above().filter(|_| up) {
            sum += a[x..x + n].iter().map(|&p| p as u32).sum::<u32>();
            of += n as u32;
        }
        (sum + of / 2).checked_div(of).map_or(128, |v| v as u8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use capture::{Codec, DecodeOptions, Decoder};

    /// Of an iPhone 14 Plus: 1284 x 2778.
    const PHONE: [&[u8]; 2] = [
        &[0x27, 0x64, 0, 0x33, 0xac, 0x56, 0x80, 0x51, 1, 0x5d, 0xe7, 0x92, 0x6e, 2, 0x1a, 2, 4],
        &[0x28, 0xee, 0x3c, 0xb0],
    ];

    #[test]
    fn splits_nal_units_of_both_start_codes() {
        let b = [0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x68, 2, 0, 0, 0, 1, 0x65, 0, 0, 3, 1];
        assert_eq!(nals(&b), [&[0x67, 1][..], &[0x68, 2], &[0x65, 0, 0, 3, 1]]);
        for b in [&[][..], &[1, 2, 3], &[0, 0, 1], &[0, 0, 1, 0, 0, 0]] {
            assert!(nals(b).is_empty());
        }
    }

    #[test]
    fn a_phones_sets_are_read() {
        let s = Sps::parse(PHONE[0]).unwrap();
        assert_eq!((s.coded(), s.crop, s.refs), ((1296, 2784), [0, 12, 0, 6], 1));
        let u = Sps::uncropped(PHONE[0]).unwrap();
        assert_eq!(Sps::parse(&u).unwrap(), Sps { crop: [0; 4], ..s });
        assert!(Pps::parse(PHONE[1]).is_some());
        assert!(Pps::parse(&s.our_pps()).is_none(), "ours is not taken for the phone's");
    }

    #[test]
    fn broken_sets_and_slices_never_panic() {
        let mut x = 9u32;
        let mut rnd = move || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x
        };
        for _ in 0..20_000 {
            let mut a = PHONE.map(<[u8]>::to_vec);
            for b in &mut a {
                for _ in 0..rnd() % 4 {
                    let i = rnd() as usize % b.len();
                    b[i] = rnd() as u8;
                }
                b.truncate(1 + rnd() as usize % b.len());
            }
            let slice: Vec<u8> = std::iter::once(0x41).chain((0..rnd() % 90).map(|_| rnd() as u8 & rnd() as u8)).collect();
            let mut s = Sets::default();
            s.take([&a[0][..], &a[1]].into_iter());
            let _ = Sps::uncropped(&a[0]);
            let _ = s.place([&slice[..]].into_iter());
            let _ = s.follow(&[&slice], Place { frame_num: 3, order: 9 });
        }
    }

    #[test]
    fn renumbering_changes_two_numbers_and_nothing_else() {
        let mut s = Sets::default();
        s.take(PHONE.into_iter());
        let mut x = 3u32;
        for _ in 0..50_000 {
            // many zeros, so that there are escapes everywhere, also where the head is cut off
            let mut body = vec![0x41, 0b1110_0001, 0x10, 0x84];
            body.extend((0..80).map(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                if x >> 30 == 0 { (x >> 24) as u8 } else { (x >> 28) as u8 & 1 }
            }));
            body.push(0x80);
            let mut nal = Vec::new();
            escape(&body, &mut nal);
            let Some((place, at)) = s.head(&nal) else { continue };
            let base = Place { frame_num: x >> 8 & 31, order: x >> 16 & 63 };
            let new = s.renumber(&nal, base).unwrap();
            let plain = unescape(&new);
            let bits = |b: &[u8]| -> Vec<u8> { b.iter().flat_map(|b| (0..8).map(move |i| b >> (7 - i) & 1)).collect() };
            let (old, got) = (bits(&body), bits(&plain));
            assert!(old.len() == got.len() && old[..at] == got[..at] && old[at + 11..] == got[at + 11..]);
            let (now, _) = s.head(&new).unwrap();
            assert_eq!((now.frame_num, now.order), (place.frame_num.wrapping_sub(base.frame_num) & 31, place.order.wrapping_sub(base.order) & 63));
            assert!((0..new.len() - 2).all(|i| new[i..i + 2] != [0, 0] || new[i + 2] >= 3), "a start code inside");
        }
    }

    /// A picture with everything in it: flat areas, stripes both ways, a slope and noise.
    pub fn drawn(w: usize, h: usize, seed: u32) -> [Vec<u8>; 3] {
        let mut x = seed | 1;
        let mut noise = move || {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 24) as u8
        };
        let mut plane = |w: usize, h: usize| {
            let mut v = vec![0; w * h];
            for r in 0..h {
                for c in 0..w {
                    v[r * w + c] = match (r * 6 / h, c * 3 / w) {
                        (0, _) => 16,
                        (1, 0) => (c * 7) as u8,
                        (1, _) => (r * 5) as u8,
                        (2, 1) => noise(),
                        (3, _) => ((r + c) / 2) as u8,
                        (4, 2) => 0,
                        _ => 200,
                    };
                }
            }
            v
        };
        [plane(w, h), plane(w / 2, h / 2), plane(w / 2, h / 2)]
    }

    fn planes<'a>(d: &'a [Vec<u8>; 3], w: usize, h: usize) -> Planes<'a> {
        Planes { y: &d[0], u: &d[1], v: &d[2], stride_y: w, stride_u: w / 2, stride_v: w / 2, width: w as u32, height: h as u32 }
    }

    #[test]
    fn our_whole_picture_is_exact() {
        let sps = Sps::parse(PHONE[0]).unwrap();
        let (w, h) = sps.coded();
        for seed in [1, 77] {
            let d = drawn(w, h, seed);
            let t = std::time::Instant::now();
            let idr = whole(&sps, &planes(&d, w, h), seed).unwrap();
            eprintln!("{} KB of {} in {:?}", idr.len() / 1024, w * h * 3 / 2048, t.elapsed());
            let (u, pps) = (Sps::uncropped(PHONE[0]).unwrap(), sps.our_pps());
            let b = [&u[..], PHONE[1], &pps, &idr].map(|n| [&[0, 0, 0, 1], n].concat()).concat();
            let mut dec = Decoder::new(Codec::H264, DecodeOptions::default()).unwrap();
            let f = dec.decode(&b, 0).unwrap().unwrap();
            assert!(!f.corrupt());
            assert_eq!(f.planes().hash(), planes(&d, w, h).hash());
        }
        assert!(whole(&sps, &planes(&drawn(32, 32, 1), 32, 32), 0).is_none());
    }

    /// Every picture of a stream as Annex B, its sets in front.
    #[derive(Default)]
    struct All(Vec<Vec<u8>>, Vec<u8>);

    impl capture::ingest::FrameSink for All {
        fn on_params(&mut self, b: &[u8]) {
            self.1 = b.to_vec();
        }
        fn on_picture(&mut self, b: &[u8], _: &mut capture::frame::FrameRecord) {
            let mut v = std::mem::take(&mut self.1);
            v.extend_from_slice(b);
            self.0.push(v);
        }
        fn on_expected_size(&mut self, _: u32, _: u32) {}
    }

    /// Real streams, in memory only: from any place on, a picture of ours and the renumbered ones after it decode to the
    /// very pixels of the phone's own stream. `IPHONE_MCP_RECORDINGS` names the folder.
    #[test]
    fn a_real_stream_goes_on_exactly_after_a_picture_of_ours() {
        let Some(dir) = std::env::var_os("IPHONE_MCP_RECORDINGS") else { return eprintln!("skipped: no recordings here") };
        for name in ["live17.vrec", "live19.csrec", "live20.csrec"] {
            let file = std::path::Path::new(&dir).join(name);
            if !file.exists() {
                continue;
            }
            let mut all = All::default();
            capture::ingest::replay::feed_unpaced(&file, &Default::default(), &mut all).unwrap();
            let (mut sets, mut dec) = (Sets::default(), Decoder::new(Codec::H264, DecodeOptions::default()).unwrap());
            // (what is left of a decoder that began at some picture of ours, and that picture's place)
            let mut other: Option<(Decoder, Place)> = None;
            let (mut starts, mut followed, mut bytes, mut ms) = (0, 0, 0, 0.0);
            for (i, b) in all.0.iter().enumerate().take(400) {
                sets.take(units(b));
                let sps = sets.sps.unwrap();
                let u = Sps::uncropped(&sets.sps_nal).unwrap();
                let annexb = |v: &[&[u8]]| v.iter().map(|n| [&[0, 0, 0, 1], *n].concat()).collect::<Vec<_>>().concat();
                let own = annexb(&units(b).map(|n| if n[0] & 31 == NAL_SPS { &u[..] } else { n }).collect::<Vec<_>>());
                let f = dec.decode(&own, 0).unwrap().unwrap();
                let whole_one = units(b).any(|n| n[0] & 31 == NAL_IDR);
                if whole_one {
                    other = None;
                }
                if let Some((d, base)) = &mut other {
                    let v = sets.follow(&nals(b), *base).expect("it can be renumbered");
                    let g = d.decode(&annexb(&v.iter().map(Vec::as_slice).collect::<Vec<_>>()), 0).unwrap().unwrap();
                    assert!(!g.corrupt() && g.planes().hash() == f.planes().hash(), "{name}: picture {i}");
                    followed += 1;
                }
                if i % 7 == 3 {
                    let t = std::time::Instant::now();
                    let ours = whole(&sps, &f.planes(), i as u32).unwrap();
                    ms += t.elapsed().as_secs_f64() * 1000.0;
                    (starts, bytes) = (starts + 1, bytes + ours.len());
                    let mut d = Decoder::new(Codec::H264, DecodeOptions::default()).unwrap();
                    let g = d.decode(&annexb(&[&u, &sets.pps_nal, &sps.our_pps(), &ours]), 0).unwrap().unwrap();
                    assert!(!g.corrupt() && g.planes().hash() == f.planes().hash(), "{name}: ours at {i}");
                    other = Some((d, sets.place(units(b)).expect("a place")));
                }
            }
            eprintln!("{name}: {starts} pictures of ours, {} KB and {:.1} ms each, {followed} after them", bytes / starts / 1024, ms / starts as f64);
            assert!(followed > 100);
        }
    }
}
