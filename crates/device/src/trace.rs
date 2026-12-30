//! com.apple.os_trace_relay: which processes run, and the log with its fields. The phone can filter by process, so the
//! lines of others never leave it. `idevice` has a reader, but it slices by lengths that the phone sent.
//!
//! Layout of a record as pymobiledevice3 found it in iOS 27.4's diagnosticd. Lines may belong to any app on the phone:
//! nothing here keeps, prints or logs one, and errors never quote them.

use std::borrow::Cow;
use std::time::Duration;

use idevice::ReadWrite;
use phone::Level;
use plist::{Dictionary, Value};
use tokio::io::AsyncReadExt;
use tokio::sync::mpsc;

use crate::error::*;
use crate::link::{limit, quiet, socket, Link};
use crate::wire;

type Res<T> = Result<T, Fail>;

const SERVICE: &str = "com.apple.os_trace_relay";
const ANSWER: Duration = Duration::from_secs(10);
const HEAD: usize = 129;
/// A message alone may take 32 KB.
const MOST: usize = 1 << 20;
/// Log messages, no activities.
const LOG_ONLY: i64 = 4;
/// As Console asks, without the bit that turns on debug and info messages in every process of the phone.
const PLAIN: i64 = 4 | 8 | 16;
const CHATTY: i64 = PLAIN | 0x20;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Record<'a> {
    pub pid: u32,
    /// When it was written, by the phone's clock: ms since 1970.
    pub at: u64,
    pub level: Level,
    /// The executable's name, without its folder.
    pub process: Cow<'a, str>,
    pub category: Cow<'a, str>,
    pub message: Cow<'a, str>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Parsed<'a> {
    Log(Record<'a>),
    /// An activity, or something newer.
    Other,
    Bad,
}

pub(crate) fn parse(b: &[u8]) -> Parsed<'_> {
    let Some(kind) = u32_at(b, 1) else { return Parsed::Bad };
    if b.len() < HEAD {
        return Parsed::Bad;
    }
    if matches!(kind, 0x02 | 0x04 | 0x10 | 0x20) {
        return Parsed::Other;
    }
    log(b).map_or(Parsed::Bad, Parsed::Log)
}

fn u16_at(b: &[u8], at: usize) -> Option<usize> {
    b.get(at..)?.first_chunk().map(|c| u16::from_le_bytes(*c) as usize)
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..)?.first_chunk().map(|c| u32::from_le_bytes(*c))
}

fn log(b: &[u8]) -> Option<Record<'_>> {
    // a longer header would have new fields at its end
    let head = Some(u32_at(b, 5)? as usize).filter(|h| (HEAD..=b.len()).contains(h)).unwrap_or(HEAD);
    let level = match b[68] {
        0 => Level::Notice,
        1 => Level::Info,
        2 => Level::Debug,
        0x10 => Level::Error,
        0x11 => Level::Fault,
        _ => return None,
    };
    let sizes = [u16_at(b, 37)?, u16_at(b, 107)?, u32_at(b, 109)? as usize, u32_at(b, 117)? as usize, u32_at(b, 121)? as usize];
    let mut rest = &b[head..];
    let mut parts = [const { Cow::Borrowed("") }; 5];
    for (part, n) in parts.iter_mut().zip(sizes) {
        let (s, r) = rest.split_at_checked(n)?;
        *part = String::from_utf8_lossy(s.split(|c| *c == 0).next().unwrap_or(&[]));
        rest = r;
    }
    let [path, _image, message, _subsystem, category] = parts;
    let process = match path {
        Cow::Borrowed(p) => Cow::Borrowed(p.rsplit('/').next().unwrap_or(p)),
        Cow::Owned(p) => Cow::Owned(p.rsplit('/').next().unwrap_or(&p).to_owned()),
    };
    let at = u64::from(u32_at(b, 55)?) * 1000 + u64::from(u32_at(b, 63)?) / 1000;
    Some(Record { pid: u32_at(b, 9)?, at, level, process, category, message })
}

async fn ask(link: &Link, request: Vec<(&str, Value)>) -> Res<(Box<dyn ReadWrite>, Dictionary)> {
    let mut s = socket(link.service(SERVICE).await?)?;
    let d: Dictionary = request.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
    let r = limit(ANSWER, async {
        wire::write(&mut s, &wire::frame(&d)?).await?;
        // one byte that nobody could explain, then an ordinary answer
        s.read_u8().await?;
        wire::read_dict(&mut s).await
    })
    .await?;
    match r.get("Status").and_then(Value::as_string) {
        None | Some("RequestSuccessful") => Ok((s, r)),
        Some(_) => Err(refused("This iPhone does not answer that question about its processes or its log.").into()),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Process {
    pub pid: u32,
    pub name: String,
}

/// Every process that runs, by id.
pub(crate) async fn processes(link: &Link) -> Res<Vec<Process>> {
    let (_, r) = ask(link, vec![("Request", "PidList".into())]).await?;
    let all = r.get("Payload").and_then(Value::as_dictionary).ok_or_else(garbled)?;
    let mut v: Vec<Process> = all
        .iter()
        .filter_map(|(k, v)| {
            let name = v.as_dictionary()?.get("ProcessName")?.as_string()?;
            Some(Process { pid: k.parse().ok()?, name: name.rsplit('/').next().unwrap_or(name).to_owned() })
        })
        .collect();
    // at least one process always runs, so this is an answer in another form and no empty phone
    if v.is_empty() {
        return Err(garbled());
    }
    v.sort_by_key(|p| p.pid);
    Ok(v)
}

/// An open stream of records. A task of its own reads it, so that nobody has to wait for a whole record, and stops
/// reading when nobody takes them.
pub(crate) struct Feed {
    rx: mpsc::Receiver<Vec<u8>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Feed {
    /// `pid` None: all processes. The phone has confirmed the stream when this returns.
    pub async fn open(link: &Link, pid: Option<u32>, chatty: bool) -> Res<Feed> {
        let pid = pid.map_or(-1, i64::from);
        let flags = if chatty { CHATTY } else { PLAIN };
        let (s, r) = ask(link, vec![("Request", "StartActivity".into()), ("Pid", pid.into()), ("MessageFilter", LOG_ONLY.into()), ("StreamFlags", flags.into())]).await?;
        if r.get("Status").is_none() {
            return Err(garbled());
        }
        let (tx, rx) = mpsc::channel(256);
        Ok(Feed { rx, task: tokio::spawn(quiet(pump(s, tx))) })
    }

    /// The next record as [`parse`] takes it. None: the stream ended, or sent what makes no sense. May be dropped halfway.
    pub async fn next(&mut self) -> Option<Vec<u8>> {
        self.rx.recv().await
    }
}

async fn pump(mut s: Box<dyn ReadWrite>, tx: mpsc::Sender<Vec<u8>>) {
    while let Ok(b) = record(&mut s).await {
        if tx.send(b).await.is_err() {
            return;
        }
    }
}

async fn record(s: &mut Box<dyn ReadWrite>) -> Res<Vec<u8>> {
    if s.read_u8().await? != 2 {
        return Err(garbled());
    }
    let n = s.read_u32_le().await? as usize;
    if n > MOST {
        return Err(garbled());
    }
    let mut b = vec![0; n];
    s.read_exact(&mut b).await?;
    Ok(b)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::fuzz::{bytes, Rng};

    /// A record as the phone writes it.
    pub fn make(pid: u32, level: u8, path: &str, category: &str, message: &str) -> Vec<u8> {
        let mut b = vec![0; HEAD];
        b[0] = 2;
        b[1] = 8;
        b[5..9].copy_from_slice(&(HEAD as u32).to_le_bytes());
        b[9..13].copy_from_slice(&pid.to_le_bytes());
        b[37..39].copy_from_slice(&(path.len() as u16 + 1).to_le_bytes());
        b[55..59].copy_from_slice(&1_798_440_000u32.to_le_bytes());
        b[63..67].copy_from_slice(&123_456u32.to_le_bytes());
        b[67] = 4;
        b[68] = level;
        b[107..109].copy_from_slice(&5u16.to_le_bytes());
        b[109..113].copy_from_slice(&(message.len() as u32 + 1).to_le_bytes());
        let label = !category.is_empty();
        b[117..121].copy_from_slice(&(if label { 4u32 } else { 0 }).to_le_bytes());
        b[121..125].copy_from_slice(&(if label { category.len() as u32 + 1 } else { 0 }).to_le_bytes());
        for s in [path, "/img", message] {
            b.extend_from_slice(s.as_bytes());
            b.push(0);
        }
        if label {
            b.extend_from_slice(b"sub\0");
            b.extend_from_slice(category.as_bytes());
            b.push(0);
        }
        b
    }

    #[test]
    fn fields() {
        let b = make(58, 0x10, "/System/Library/CoreServices/SpringBoard.app/SpringBoard", "net", "caf\u{e9} failed");
        let Parsed::Log(r) = parse(&b) else { panic!() };
        assert_eq!((r.pid, r.at, r.level, &*r.process, &*r.category, &*r.message), (58, 1_798_440_000_123, Level::Error, "SpringBoard", "net", "caf\u{e9} failed"));
        let b = make(1, 0, "x", "", "");
        let Parsed::Log(r) = parse(&b) else { panic!() };
        assert_eq!((&*r.process, &*r.category, &*r.message), ("x", "", ""));
        let mut b = make(1, 0, "x", "", "y");
        b[1] = 2;
        assert_eq!(parse(&b), Parsed::Other);
        b[1] = 8;
        b[68] = 7;
        assert_eq!(parse(&b), Parsed::Bad);
    }

    #[test]
    fn cut_huge_zero_and_random_lengths() {
        let good = make(58, 0, "/a/SpringBoard", "cat", "a message");
        for i in 0..good.len() {
            // the strings are cut, or a length says more than there is
            assert_eq!(parse(&good[..i]), Parsed::Bad, "{i}");
        }
        for at in [5, 37, 107, 109, 117, 121] {
            for v in [0u32, 1, 0xffff, 0x7fff_ffff, u32::MAX] {
                let mut b = good.clone();
                b[at..at + 2].copy_from_slice(&v.to_le_bytes()[..2]);
                parse(&b);
                b[at..at + 4].copy_from_slice(&v.to_le_bytes());
                parse(&b);
            }
        }
        let mut r = Rng(11);
        for _ in 0..30_000 {
            parse(&bytes(&mut r, 400));
            let mut b = good.clone();
            for _ in 0..4 {
                let i = r.next() as usize % b.len();
                b[i] = r.next() as u8;
            }
            parse(&b);
        }
    }

    #[tokio::test]
    async fn a_stream_that_makes_no_sense_ends() {
        use tokio::io::AsyncWriteExt;
        for (bytes, records) in [(&b"\x02\x03\0\0\0abc\x01"[..], 1), (b"\x02\xff\xff\xff\xffx", 0), (b"\x02\x05\0\0\0ab", 0), (b"", 0), (b"\x02\0\0\0\0\x02\x01\0\0\0a", 2)] {
            let (a, mut b) = tokio::io::duplex(1024);
            b.write_all(bytes).await.unwrap();
            drop(b);
            let (tx, mut rx) = mpsc::channel(8);
            pump(Box::new(a), tx).await;
            let mut n = 0;
            while rx.recv().await.is_some() {
                n += 1;
            }
            assert_eq!(n, records);
        }
    }
}
