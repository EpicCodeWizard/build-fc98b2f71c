//! Packets as com.apple.pcapd sends them, and as a .pcap file holds them.

use std::io::{self, Write};

const HEAD: usize = 95;
const SNAP: usize = 262_144;

pub(crate) struct Packet {
    pub secs: u32,
    pub micros: u32,
    /// An Ethernet frame, made up around the packet for interfaces without one.
    pub frame: Vec<u8>,
}

pub(crate) fn packet(b: &[u8]) -> Option<Packet> {
    let n = |at: usize| Some(u32::from_be_bytes(*b.get(at..)?.first_chunk()?));
    let head = n(0)? as usize;
    let (len, before) = (n(5)? as usize, n(17)?);
    let (secs, micros) = (n(87)?, n(91)?);
    if head < HEAD {
        return None;
    }
    let data = b.get(head..head.checked_add(len)?)?;
    let bare = match before {
        0 => Some(data),
        // cellular: the address family, then the packet
        _ if b[25..41].starts_with(b"pdp_ip") => Some(data.get(4..)?),
        _ => None,
    };
    let frame = match bare {
        Some(ip) => {
            let kind = if ip.first().is_some_and(|v| v >> 4 == 6) { [0x86, 0xdd] } else { [0x08, 0x00] };
            [&[0; 12][..], &kind, ip].concat()
        }
        None => data.to_vec(),
    };
    Some(Packet { secs, micros, frame })
}

pub(crate) fn file_header(w: &mut impl Write) -> io::Result<()> {
    w.write_all(&0xa1b2_c3d4u32.to_le_bytes())?;
    w.write_all(&[2, 0, 4, 0])?;
    w.write_all(&[0; 8])?;
    w.write_all(&(SNAP as u32).to_le_bytes())?;
    // Ethernet
    w.write_all(&1u32.to_le_bytes())
}

pub(crate) fn record(w: &mut impl Write, p: &Packet) -> io::Result<()> {
    let kept = &p.frame[..p.frame.len().min(SNAP)];
    for n in [p.secs, p.micros, kept.len() as u32, p.frame.len() as u32] {
        w.write_all(&n.to_le_bytes())?;
    }
    w.write_all(kept)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::fuzz::{bytes, Rng};

    fn make(interface: &str, before: u32, data: &[u8]) -> Vec<u8> {
        let mut b = vec![0; HEAD];
        b[..4].copy_from_slice(&(HEAD as u32).to_be_bytes());
        b[5..9].copy_from_slice(&(data.len() as u32).to_be_bytes());
        b[17..21].copy_from_slice(&before.to_be_bytes());
        b[25..25 + interface.len()].copy_from_slice(interface.as_bytes());
        b[87..91].copy_from_slice(&5u32.to_be_bytes());
        b[91..95].copy_from_slice(&6u32.to_be_bytes());
        b.extend_from_slice(data);
        b
    }

    #[test]
    fn frames() {
        let p = packet(&make("en0", 14, &[7; 20])).unwrap();
        assert_eq!((p.secs, p.micros, p.frame), (5, 6, vec![7; 20]));
        let p = packet(&make("utun1", 0, &[0x60, 1])).unwrap();
        assert_eq!(p.frame[12..], [0x86, 0xdd, 0x60, 1]);
        let p = packet(&make("pdp_ip0", 4, &[2, 0, 0, 0, 0x45, 1])).unwrap();
        assert_eq!(p.frame[12..], [0x08, 0, 0x45, 1]);
    }

    #[test]
    fn file() {
        let mut f = Vec::new();
        file_header(&mut f).unwrap();
        assert_eq!(f, [0xd4, 0xc3, 0xb2, 0xa1, 2, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0, 1, 0, 0, 0]);
        record(&mut f, &Packet { secs: 1, micros: 2, frame: vec![9; 3] }).unwrap();
        assert_eq!(f[24..], [1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 3, 0, 0, 0, 9, 9, 9]);
    }

    #[test]
    fn random_and_truncated() {
        let mut r = Rng(4);
        let good = make("pdp_ip0", 4, &[1; 9]);
        for i in 0..good.len() {
            assert!(packet(&good[..i]).is_none());
        }
        for _ in 0..20_000 {
            let mut b = bytes(&mut r, 200);
            packet(&b);
            if b.len() > 24 {
                b[..4].copy_from_slice(&((r.next() % 120) as u32).to_be_bytes());
                b[5..9].copy_from_slice(&((r.next() % 120) as u32).to_be_bytes());
                packet(&b);
            }
        }
    }
}
