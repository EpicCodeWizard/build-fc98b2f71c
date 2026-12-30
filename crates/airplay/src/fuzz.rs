//! Random and damaged bytes for every parser the network reaches.

pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    pub fn bytes(&mut self, most: usize) -> Vec<u8> {
        (0..self.below(most)).map(|_| self.next() as u8).collect()
    }

    /// `seed` with a few bytes changed, and often cut short.
    pub fn damage(&mut self, seed: &[u8]) -> Vec<u8> {
        let mut b = seed.to_vec();
        for _ in 0..self.below(6) {
            let i = self.below(b.len());
            if let Some(x) = b.get_mut(i) {
                *x = self.next() as u8;
            }
        }
        if self.below(3) == 0 {
            let n = self.below(b.len() + 1);
            b.truncate(n);
        }
        b
    }
}

/// Binary plist: lists of lists, each holding the one before it `wide` times.
pub fn bomb(levels: u8, wide: usize) -> Vec<u8> {
    let mut b = b"bplist00".to_vec();
    let mut at = vec![b.len() as u16];
    b.push(0x09);
    for i in 0..levels {
        at.push(b.len() as u16);
        b.extend([0xaf, 0x10, wide as u8]);
        b.extend(vec![i; wide]);
    }
    let table = b.len() as u64;
    at.iter().for_each(|a| b.extend(a.to_be_bytes()));
    b.extend([0, 0, 0, 0, 0, 0, 2, 1]);
    [at.len() as u64, levels as u64, table].iter().for_each(|n| b.extend(n.to_be_bytes()));
    b
}

mod tests {
    use plist::Value;

    use super::*;
    use crate::dns::{Message, RData, Record};
    use crate::protocol::fairplay::PlayFair;
    use crate::protocol::mirror::{self, Codec, Header, build};
    use crate::protocol::plistv::{self, dict, dict_binary};
    use crate::protocol::{pairing, pin, rtsp, timing};

    #[test]
    fn no_parser_panics() {
        let mut r = Rng(1);
        let stream = |t: i64| Value::Dictionary(dict(vec![("type", Value::Integer(t.into())), ("streamConnectionID", Value::Integer((-5i64).into()))]));
        let dns = Message {
            answers: vec![
                Record { name: "a._b._tcp.local".into(), rtype: 33, class: 1, ttl: 1, data: RData::Srv { priority: 0, weight: 0, port: 1, target: "c.local".into() } },
                Record { name: "a._b._tcp.local".into(), rtype: 16, class: 1, ttl: 1, data: RData::Txt(vec![b"identifier=x".to_vec()]) },
            ],
            ..Default::default()
        };
        let seeds = [
            dict_binary(dict(vec![("streams", Value::Array(vec![stream(110), stream(96)]))])),
            dict_binary(dict(vec![("method", "pin".into()), ("user", "x".into())])),
            dict_binary(dict(vec![("pk", Value::Data(vec![7; 256])), ("proof", Value::Data(vec![7; 20]))])),
            bomb(3, 12),
            bomb(9, 200),
            build::avcc(&[0x67, 0x64, 0, 0x28, 1, 2, 3], &[0x68, 1]),
            build::hvc1_entry(&[0x40, 1, 2], &[0x42, 1, 2], &[0x44, 1, 2]),
            build::length_prefixed(&[&[0x65, 1, 2], &[0x41, 3]]),
            b"SETUP rtsp://1.2.3.4/5 RTSP/1.0\r\nCSeq: 1\r\nContent-Length: 3\r\n\r\nabc".to_vec(),
            timing::TimingPacket::request(5).encode().to_vec(),
            dns.encode(),
        ];
        let id = pairing::Identity::random();
        for round in 0..30_000usize {
            let b = if round % 3 == 0 { r.bytes(300) } else { let i = r.below(seeds.len()); r.damage(&seeds[i]) };
            if let Ok(d) = plistv::parse_dict(&b) {
                let _ = (plistv::stream_types(&d), plistv::get_u64_bits(&d, "streamConnectionID"));
                // modular arithmetic on every round would take minutes
                if round % 97 == 0 {
                    let _ = pin::Setup::default().handle(&d, Some("1234"), &[1; 32]);
                }
            }
            let _ = mirror::parse_codec_payload(&b);
            let mut st = Vec::new();
            let _ = mirror::annexb_in_place(&mut b.clone(), Codec::H264, &mut st);
            let _ = mirror::annexb_copy(&b, 1 + round % 4, Codec::H264, &mut Vec::new(), &mut st);
            if let Some(t) = timing::TimingPacket::decode(&b) {
                let _ = timing::sample(&t, i64::MAX);
            }
            let _ = PlayFair::default().setup(&b);
            let _ = rtsp::take_message(&mut b.clone());
            let _ = Message::decode(&b);
            let _ = pairing::PairVerify::default().handle(&id, &b);
            if let Some(h) = b.first_chunk::<128>() {
                let _ = Header::parse(h).format();
            }
        }
    }

    #[test]
    fn playfair_takes_any_bytes() {
        let mut r = Rng(2);
        for _ in 0..3000 {
            let mut m: Vec<u8> = (0..164).map(|_| r.next() as u8).collect();
            m[..5].copy_from_slice(b"FPLY\x03");
            m[12] = r.below(5) as u8;
            let mut p = PlayFair::default();
            p.setup(&m).unwrap();
            let e: Vec<u8> = (0..72).map(|_| r.next() as u8).collect();
            assert_eq!(p.decrypt_key(&e).is_ok(), m[12] < 4);
        }
    }

    #[test]
    fn plist_bombs_are_refused() {
        let mut v = Value::Boolean(true);
        for _ in 0..40 {
            v = Value::Dictionary(dict(vec![("streams", v)]));
        }
        assert!(plistv::parse(&plistv::to_binary(&v)).is_err());
        let wide = Value::Array((0..10_000).map(|i| Value::Integer(i.into())).collect());
        assert!(plistv::parse(&plistv::to_binary(&wide)).is_err());
    }

    fn weigh(v: &Value) -> (usize, usize, usize) {
        let all = |c: &mut dyn Iterator<Item = &Value>| c.map(weigh).fold((1, 0, 1), |a, b| (a.0 + b.0, a.1 + b.1, a.2.max(b.2 + 1)));
        match v {
            Value::Array(a) => all(&mut a.iter()),
            Value::Dictionary(d) => all(&mut d.values()),
            Value::Data(d) => (1, d.len(), 1),
            Value::String(s) => (1, s.len(), 1),
            _ => (1, 0, 1),
        }
    }

    /// Whatever is let through stays within the limits once it is built.
    #[test]
    fn plists_are_weighed_right() {
        let mut r = Rng(9);
        let nested = Value::Array(vec![Value::Dictionary(dict(vec![("a", Value::Data(vec![1; 40])), ("b", "\u{e9}".into()), ("c", Value::Array(vec![1.into(), Value::Real(2.0), true.into()]))]))]);
        let seeds = [plistv::to_binary(&nested), bomb(3, 12), bomb(2, 60), bomb(3, 9)];
        assert!(seeds.iter().all(|s| plistv::parse(s).is_ok()));
        let mut let_through = 0;
        for i in 0..60_000 {
            if let Ok(v) = plistv::parse(&r.damage(&seeds[i % seeds.len()])) {
                let (items, bytes, depth) = weigh(&v);
                assert!(items <= 4096 && bytes <= 64 << 10 && depth <= 12);
                let_through += 1;
            }
        }
        assert!(let_through > 1000);
    }
}
