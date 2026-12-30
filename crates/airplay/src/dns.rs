//! DNS messages, as much of them as browsing for a phone on the local network takes. The parser
//! follows compression pointers; names are written uncompressed.

use std::net::Ipv4Addr;

pub const T_A: u16 = 1;
pub const T_PTR: u16 = 12;
pub const T_TXT: u16 = 16;
pub const T_SRV: u16 = 33;
pub const CLASS_IN: u16 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RData {
    A(Ipv4Addr),
    Ptr(String),
    Txt(Vec<Vec<u8>>),
    Srv { priority: u16, weight: u16, port: u16, target: String },
    Other(Vec<u8>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub name: String,
    pub rtype: u16,
    /// Class including the cache flush bit.
    pub class: u16,
    pub ttl: u32,
    pub data: RData,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub name: String,
    pub qtype: u16,
    /// Class including the unicast response (QU) bit.
    pub qclass: u16,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Message {
    pub id: u16,
    pub flags: u16,
    pub questions: Vec<Question>,
    pub answers: Vec<Record>,
    pub authority: Vec<Record>,
    pub additional: Vec<Record>,
}

fn put_name(out: &mut Vec<u8>, name: &str) {
    for label in name.split('.').filter(|l| !l.is_empty()) {
        let b = label.as_bytes();
        let n = b.len().min(63);
        out.push(n as u8);
        out.extend_from_slice(&b[..n]);
    }
    out.push(0);
}

fn put_record(out: &mut Vec<u8>, r: &Record) {
    put_name(out, &r.name);
    out.extend_from_slice(&r.rtype.to_be_bytes());
    out.extend_from_slice(&r.class.to_be_bytes());
    out.extend_from_slice(&r.ttl.to_be_bytes());
    let mut d = Vec::new();
    match &r.data {
        RData::A(ip) => d.extend_from_slice(&ip.octets()),
        RData::Ptr(n) => put_name(&mut d, n),
        RData::Txt(items) => {
            for i in items {
                let n = i.len().min(255);
                d.push(n as u8);
                d.extend_from_slice(&i[..n]);
            }
            if items.is_empty() {
                d.push(0);
            }
        }
        RData::Srv { priority, weight, port, target } => {
            d.extend_from_slice(&priority.to_be_bytes());
            d.extend_from_slice(&weight.to_be_bytes());
            d.extend_from_slice(&port.to_be_bytes());
            put_name(&mut d, target);
        }
        RData::Other(b) => d.extend_from_slice(b),
    }
    out.extend_from_slice(&(d.len() as u16).to_be_bytes());
    out.extend_from_slice(&d);
}

impl Message {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(512);
        out.extend_from_slice(&self.id.to_be_bytes());
        out.extend_from_slice(&self.flags.to_be_bytes());
        for n in [self.questions.len(), self.answers.len(), self.authority.len(), self.additional.len()] {
            out.extend_from_slice(&(n as u16).to_be_bytes());
        }
        for q in &self.questions {
            put_name(&mut out, &q.name);
            out.extend_from_slice(&q.qtype.to_be_bytes());
            out.extend_from_slice(&q.qclass.to_be_bytes());
        }
        for r in self.answers.iter().chain(&self.authority).chain(&self.additional) {
            put_record(&mut out, r);
        }
        out
    }

    pub fn decode(b: &[u8]) -> Result<Message, String> {
        let mut p = Parser { b, pos: 0 };
        let id = p.u16()?;
        let flags = p.u16()?;
        let counts = [p.u16()?, p.u16()?, p.u16()?, p.u16()?];
        let mut m = Message { id, flags, ..Default::default() };
        for _ in 0..counts[0] {
            let name = p.name()?;
            m.questions.push(Question { name, qtype: p.u16()?, qclass: p.u16()? });
        }
        for (i, list) in [&mut m.answers, &mut m.authority, &mut m.additional].into_iter().enumerate() {
            for _ in 0..counts[i + 1] {
                list.push(p.record()?);
            }
        }
        Ok(m)
    }
}

struct Parser<'a> {
    b: &'a [u8],
    pos: usize,
}

impl Parser<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], String> {
        let s = self.b.get(self.pos..).and_then(|r| r.get(..n)).ok_or("dns: truncated")?;
        self.pos += n;
        Ok(s)
    }
    fn u16(&mut self) -> Result<u16, String> {
        let s = self.take(2)?;
        Ok(u16::from_be_bytes([s[0], s[1]]))
    }
    fn u32(&mut self) -> Result<u32, String> {
        let s = self.take(4)?;
        Ok(u32::from_be_bytes(s.try_into().unwrap()))
    }
    fn name(&mut self) -> Result<String, String> {
        let (n, end) = read_name(self.b, self.pos)?;
        self.pos = end;
        Ok(n)
    }
    fn record(&mut self) -> Result<Record, String> {
        let name = self.name()?;
        let rtype = self.u16()?;
        let class = self.u16()?;
        let ttl = self.u32()?;
        let len = self.u16()? as usize;
        let start = self.pos;
        let raw = self.take(len)?.to_vec();
        let data = match rtype {
            T_A if len == 4 => RData::A(Ipv4Addr::new(raw[0], raw[1], raw[2], raw[3])),
            T_PTR => RData::Ptr(read_name(self.b, start)?.0),
            T_TXT => {
                let mut items = Vec::new();
                let mut i = 0;
                while i < raw.len() {
                    let n = raw[i] as usize;
                    items.push(raw.get(i + 1..i + 1 + n).ok_or("dns: bad txt")?.to_vec());
                    i += 1 + n;
                }
                RData::Txt(items)
            }
            T_SRV if len >= 7 => RData::Srv {
                priority: u16::from_be_bytes([raw[0], raw[1]]),
                weight: u16::from_be_bytes([raw[2], raw[3]]),
                port: u16::from_be_bytes([raw[4], raw[5]]),
                target: read_name(self.b, start + 6)?.0,
            },
            _ => RData::Other(raw),
        };
        Ok(Record { name, rtype, class, ttl, data })
    }
}

/// Reads a possibly compressed name; returns it and the offset after it in place.
fn read_name(b: &[u8], mut pos: usize) -> Result<(String, usize), String> {
    let mut labels: Vec<String> = Vec::new();
    let mut end = None;
    let mut jumps = 0;
    // by way of pointers every record could name the whole packet
    let mut size = 0;
    loop {
        let len = *b.get(pos).ok_or("dns: truncated name")? as usize;
        if len == 0 {
            pos += 1;
            break;
        }
        if len & 0xc0 == 0xc0 {
            let lo = *b.get(pos + 1).ok_or("dns: truncated pointer")? as usize;
            if end.is_none() {
                end = Some(pos + 2);
            }
            jumps += 1;
            if jumps > 32 {
                return Err("dns: pointer loop".into());
            }
            pos = ((len & 0x3f) << 8) | lo;
            continue;
        }
        size += len + 1;
        if len > 63 || size > 255 {
            return Err("dns: name too long".into());
        }
        let l = b.get(pos + 1..pos + 1 + len).ok_or("dns: truncated label")?;
        labels.push(String::from_utf8_lossy(l).into_owned());
        pos += 1 + len;
    }
    Ok((labels.join("."), end.unwrap_or(pos)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_compression() {
        let r = |name: &str, rtype, data| Record { name: name.into(), rtype, class: 1, ttl: 120, data };
        let m = Message {
            flags: 0x8400,
            answers: vec![
                r("_x._tcp.local", T_PTR, RData::Ptr("a@b._x._tcp.local".into())),
                r("a@b._x._tcp.local", T_SRV, RData::Srv { priority: 0, weight: 0, port: 32498, target: "phone.local".into() }),
                r("a@b._x._tcp.local", T_TXT, RData::Txt(vec![b"k=v".to_vec()])),
            ],
            additional: vec![r("phone.local", T_A, RData::A(Ipv4Addr::new(192, 168, 1, 7)))],
            ..Default::default()
        };
        assert_eq!(Message::decode(&m.encode()).unwrap(), m);
        // a second question that points back at "_tcp.local"
        let mut q = vec![0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0];
        put_name(&mut q, "_airplay._tcp.local");
        q.extend_from_slice(&[0, 12, 0x80, 1, 5]);
        q.extend_from_slice(b"_raop");
        q.extend_from_slice(&[0xc0, 12 + 9, 0, 12, 0, 1]);
        assert_eq!(Message::decode(&q).unwrap().questions[1].name, "_raop._tcp.local");
        // a name that goes on through the whole packet
        let mut long = vec![0; 12];
        long[5] = 1;
        long.extend([&[63][..], &[b'a'; 63]].concat().repeat(5));
        long.extend([0, 0, 1, 0, 1]);
        assert!(Message::decode(&long).unwrap_err().contains("long"));
        // a pointer to itself
        assert!(Message::decode(&[0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0xc0, 12]).is_err());
    }
}
