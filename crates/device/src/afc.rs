//! Apple File Conduit. `idevice` has a client, but it panics on a malformed header length, and it
//! waits for each answer before the next question, which makes long folders slow.

use idevice::afc::errors::AfcError;
use idevice::{Idevice, ReadWrite};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use std::time::Duration;

use crate::error::*;
use crate::link::{limit, socket};

type Res<T> = Result<T, Fail>;

const MAGIC: &[u8; 8] = b"CFA6LPAA";
const HEAD: usize = 40;
const MAX_REPLY: usize = 16 << 20;
pub(crate) const READ: usize = 1 << 20;
pub(crate) const WRITE: usize = 256 << 10;
const ANSWER: Duration = Duration::from_secs(30);
/// Questions sent before the first answer is read. Small enough to fit every buffer on the way.
const AHEAD: usize = 32;

mod op {
    pub const STATUS: u64 = 1;
    pub const LIST: u64 = 3;
    pub const REMOVE: u64 = 8;
    pub const MKDIR: u64 = 9;
    pub const STAT: u64 = 10;
    pub const DISK: u64 = 11;
    pub const OPEN: u64 = 13;
    pub const READ: u64 = 15;
    pub const WRITE: u64 = 16;
    pub const CLOSE: u64 = 20;
}

#[derive(Debug, PartialEq, Eq)]
struct Head {
    /// Bytes after the header, and how many of them are arguments.
    body: usize,
    args: usize,
    number: u64,
    op: u64,
}

fn head(b: &[u8; HEAD]) -> Option<Head> {
    let n = |i: usize| u64::from_le_bytes(b[i * 8..i * 8 + 8].try_into().unwrap());
    let body = usize::try_from(n(1)).ok()?.checked_sub(HEAD)?;
    let args = usize::try_from(n(2)).ok()?.checked_sub(HEAD)?;
    (&b[..8] == MAGIC && args <= body && body <= MAX_REPLY).then_some(Head { body, args, number: n(3), op: n(4) })
}

/// NUL-separated strings.
fn strings(b: &[u8]) -> impl Iterator<Item = String> + '_ {
    b.split(|b| *b == 0).filter(|s| !s.is_empty()).map(|s| String::from_utf8_lossy(s).into_owned())
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Stat {
    pub dir: bool,
    pub file: bool,
    pub size: u64,
    /// Nanoseconds since 1970.
    pub modified: Option<i64>,
    pub made: Option<i64>,
}

fn stat(b: &[u8]) -> Stat {
    let mut s = Stat::default();
    let mut it = strings(b);
    while let (Some(k), Some(v)) = (it.next(), it.next()) {
        match k.as_str() {
            "st_size" => s.size = v.parse().unwrap_or(0),
            "st_mtime" => s.modified = v.parse().ok(),
            "st_birthtime" => s.made = v.parse().ok(),
            "st_ifmt" => (s.dir, s.file) = (v == "S_IFDIR", v == "S_IFREG"),
            _ => {}
        }
    }
    s
}

pub(crate) struct Afc {
    s: Box<dyn ReadWrite>,
    sent: u64,
    answered: u64,
    buf: Vec<u8>,
}

impl Afc {
    pub fn new(d: Idevice) -> Res<Afc> {
        Ok(Afc { s: socket(d)?, sent: 0, answered: 0, buf: Vec::new() })
    }

    async fn send(&mut self, op: u64, args: &[u8], data: &[u8]) -> Res<()> {
        let this = HEAD + args.len();
        let mut m = Vec::with_capacity(this);
        m.extend_from_slice(MAGIC);
        for n in [(this + data.len()) as u64, this as u64, self.sent, op] {
            m.extend_from_slice(&n.to_le_bytes());
        }
        m.extend_from_slice(args);
        self.sent += 1;
        limit(ANSWER, async {
            self.s.write_all(&m).await?;
            self.s.write_all(data).await?;
            self.s.flush().await
        })
        .await
    }

    /// The next answer: where its data starts in `buf`. The error inside is the phone's.
    async fn answer(&mut self) -> Res<Result<usize, AfcError>> {
        let mut h = [0; HEAD];
        limit(ANSWER, self.s.read_exact(&mut h)).await?;
        let h = head(&h).filter(|h| h.number == self.answered).ok_or_else(garbled)?;
        self.answered += 1;
        self.buf.resize(h.body, 0);
        limit(ANSWER, self.s.read_exact(&mut self.buf)).await?;
        if h.op == op::STATUS {
            let code = self.buf.first_chunk::<8>().ok_or_else(garbled)?;
            match AfcError::from(u64::from_le_bytes(*code)) {
                AfcError::Success => {}
                e => return Ok(Err(e)),
            }
        }
        Ok(Ok(h.args))
    }

    async fn call(&mut self, op: u64, args: &[u8], data: &[u8]) -> Res<&[u8]> {
        self.send(op, args, data).await?;
        let at = self.answer().await?.map_err(afc)?;
        Ok(&self.buf[at..])
    }

    /// None when there is nothing at `path`.
    pub async fn stat(&mut self, path: &str) -> Res<Option<Stat>> {
        self.send(op::STAT, path.as_bytes(), &[]).await?;
        match self.answer().await? {
            Ok(at) => Ok(Some(stat(&self.buf[at..]))),
            Err(AfcError::ObjectNotFound) => Ok(None),
            Err(e) => Err(afc(e).into()),
        }
    }

    /// Everything in a folder, by name. What can't be examined is left empty rather than left out.
    pub async fn list(&mut self, dir: &str) -> Res<Vec<(String, Stat)>> {
        let mut names: Vec<String> = strings(self.call(op::LIST, dir.as_bytes(), &[]).await?).filter(|n| n != "." && n != "..").collect();
        names.sort();
        let mut all = Vec::with_capacity(names.len());
        let dir = dir.trim_end_matches('/');
        for some in names.chunks(AHEAD) {
            for n in some {
                self.send(op::STAT, format!("{dir}/{n}").as_bytes(), &[]).await?;
            }
            for n in some {
                let s = self.answer().await?.map(|at| stat(&self.buf[at..])).unwrap_or_default();
                all.push((n.clone(), s));
            }
        }
        Ok(all)
    }

    /// All and free bytes of the volume that holds the user's data.
    pub async fn disk(&mut self) -> Res<(Option<u64>, Option<u64>)> {
        let v: Vec<String> = strings(self.call(op::DISK, &[], &[]).await?).collect();
        let of = |k: &str| v.chunks_exact(2).find(|c| c[0] == k)?[1].parse().ok();
        Ok((of("FSTotalBytes"), of("FSFreeBytes")))
    }

    pub async fn mkdir(&mut self, path: &str) -> Res<()> {
        self.call(op::MKDIR, path.as_bytes(), &[]).await.map(drop)
    }

    pub async fn remove(&mut self, path: &str) -> Res<()> {
        self.call(op::REMOVE, path.as_bytes(), &[]).await.map(drop)
    }

    async fn open(&mut self, path: &str, mode: u64) -> Res<[u8; 8]> {
        self.send(op::OPEN, &[&mode.to_le_bytes(), path.as_bytes()].concat(), &[]).await?;
        self.answer().await?.map_err(afc)?;
        self.buf.first_chunk().copied().ok_or_else(garbled)
    }

    async fn close(&mut self, file: [u8; 8]) -> Res<()> {
        self.call(op::CLOSE, &file, &[]).await.map(drop)
    }

    /// The whole file, piece by piece.
    pub async fn read(&mut self, path: &str, mut to: impl FnMut(&[u8]) -> proto::Result<()>) -> Res<u64> {
        let file = self.open(path, 1).await?;
        let ask = [file, (READ as u64).to_le_bytes()].concat();
        let mut n = 0;
        loop {
            self.send(op::READ, &ask, &[]).await?;
            let at = match self.answer().await? {
                Ok(at) => at,
                Err(AfcError::EndOfData) => break,
                Err(e) => return Err(afc(e).into()),
            };
            let piece = &self.buf[at..];
            if piece.is_empty() {
                break;
            }
            to(piece)?;
            n += piece.len() as u64;
        }
        self.close(file).await?;
        Ok(n)
    }

    /// The beginning of a file, `most` bytes of it.
    pub async fn read_start(&mut self, path: &str, most: usize) -> Res<Vec<u8>> {
        let file = self.open(path, 1).await?;
        let mut out = Vec::new();
        while out.len() < most {
            let want = (most - out.len()).min(READ) as u64;
            self.send(op::READ, &[file, want.to_le_bytes()].concat(), &[]).await?;
            let at = match self.answer().await? {
                Ok(at) => at,
                Err(AfcError::EndOfData) => break,
                Err(e) => return Err(afc(e).into()),
            };
            if self.buf.len() == at {
                break;
            }
            out.extend_from_slice(&self.buf[at..]);
        }
        out.truncate(most);
        self.close(file).await?;
        Ok(out)
    }

    /// Creates or replaces a file with what `from` puts in the buffer, until it puts nothing.
    pub async fn write(&mut self, path: &str, mut from: impl FnMut(&mut [u8]) -> proto::Result<usize>) -> Res<u64> {
        let file = self.open(path, 3).await?;
        let (mut piece, mut n) = (vec![0; WRITE], 0);
        loop {
            let got = from(&mut piece)?;
            if got == 0 {
                break;
            }
            self.call(op::WRITE, &file, &piece[..got]).await?;
            n += got as u64;
        }
        // the phone may only notice here that it is full
        self.close(file).await?;
        Ok(n)
    }
}

/// A path as the phone's file service wants it. `..` never gets there.
pub(crate) fn device_path(path: &str) -> proto::Result<String> {
    let path = path.replace('\\', "/");
    if path.contains('\0') || path.split('/').any(|p| p == "..") {
        return Err(bad("Paths on the iPhone can't contain `..`."));
    }
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    Ok(format!("/{}", parts.join("/")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fuzz::{bytes, Rng};

    #[test]
    fn header_limits() {
        let make = |total: u64, this: u64| {
            let mut b = [0; HEAD];
            b[..8].copy_from_slice(MAGIC);
            b[8..16].copy_from_slice(&total.to_le_bytes());
            b[16..24].copy_from_slice(&this.to_le_bytes());
            b[24] = 7;
            b[32] = 2;
            b
        };
        assert_eq!(head(&make(50, 48)), Some(Head { body: 10, args: 8, number: 7, op: 2 }));
        for (t, h) in [(0, 0), (39, 40), (40, 39), (48, 50), (u64::MAX, 40), (40 + (17 << 20), 40)] {
            assert_eq!(head(&make(t, h)), None, "{t} {h}");
        }
        assert_eq!(head(&[0; HEAD]), None);
    }

    #[test]
    fn attributes() {
        let s = stat(b"st_size\x001234\0st_blocks\x008\0st_ifmt\0S_IFREG\0st_mtime\x001700000000000000000\0st_birthtime\x005\0odd\0");
        assert_eq!(s, Stat { dir: false, file: true, size: 1234, modified: Some(1_700_000_000_000_000_000), made: Some(5) });
    }

    #[test]
    fn paths() {
        assert_eq!(device_path("").unwrap(), "/");
        assert_eq!(device_path("DCIM\\100APPLE//./a..b.jpg").unwrap(), "/DCIM/100APPLE/a..b.jpg");
        for p in ["..", "/a/../b", "a\\..\\b", "x\0y", "a/.."] {
            assert!(device_path(p).is_err(), "{p:?}");
        }
    }

    #[test]
    fn random_bytes() {
        let mut r = Rng(1);
        for _ in 0..20_000 {
            let b = bytes(&mut r, 200);
            stat(&b);
            if let Some(h) = b.first_chunk::<HEAD>() {
                let mut h = *h;
                h[..8].copy_from_slice(MAGIC);
                if let Some(h) = head(&h) {
                    assert!(h.args <= h.body && h.body <= MAX_REPLY);
                }
            }
        }
    }

    #[tokio::test]
    async fn random_answers_end_in_an_error() {
        let mut r = Rng(2);
        for _ in 0..300 {
            let (a, mut b) = tokio::io::duplex(1 << 16);
            let mut junk = bytes(&mut r, 300);
            if junk.len() >= HEAD {
                junk[..8].copy_from_slice(MAGIC);
                let n = junk.len() as u64;
                junk[8..16].copy_from_slice(&n.to_le_bytes());
                junk[16..24].copy_from_slice(&(40 + r.next() % (n - 39)).to_le_bytes());
                junk[24..32].fill(0);
                junk[32..40].copy_from_slice(&(r.next() % 20).to_le_bytes());
            }
            b.write_all(&junk).await.unwrap();
            let mut c = Afc::new(Idevice::new(Box::new(a), "")).unwrap_or_else(|_| unreachable!());
            let t = tokio::spawn(async move {
                let _ = c.list("/").await;
                c.read("/x", |_| Ok(())).await.is_err()
            });
            // keeps reading so that the client never blocks, then hangs up
            tokio::spawn(async move {
                let mut sink = [0; 512];
                let _ = tokio::time::timeout(Duration::from_millis(1), b.read(&mut sink)).await;
            });
            assert!(t.await.unwrap());
        }
    }
}
