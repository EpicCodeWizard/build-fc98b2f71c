//! Phones over Wi-Fi: finding them, and the one [`Link`] that each of them wants.

use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use airplay::lockdown::{browse, Link, Record, Stream, PORT};
use proto::{Code, Error};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::error::*;
use crate::records::Records;

const BROWSE: Duration = Duration::from_millis(1500);
const OPEN: Duration = Duration::from_secs(5);
/// A link nobody uses is let go after this, since its heartbeat keeps the phone's radio awake.
const IDLE: Duration = Duration::from_secs(30);
/// Phones that don't say who they are but may still be the right one.
const GUESSES: usize = 6;

/// Services over Wi-Fi, for phones that trusted this PC over a cable once and had
/// [`crate::Phone::allow_wifi`]. Off until [`Wifi::turn`], and nothing touches the network before.
///
/// Make one and give clones to every [`crate::Mux`]: a phone wants all of a PC's connections to
/// share a heartbeat.
#[derive(Clone, Default)]
pub struct Wifi(Arc<Inner>);

type Addresses = Box<dyn Fn() -> Vec<SocketAddr> + Send + Sync>;

#[derive(Default)]
struct Inner {
    on: AtomicBool,
    /// Instead of browsing.
    fixed: Option<Addresses>,
    phones: Mutex<HashMap<String, Arc<tokio::sync::Mutex<Place>>>>,
}

#[derive(Default)]
struct Place {
    link: Option<Arc<Link>>,
    used: Option<Instant>,
    /// Where the phone was last.
    at: Option<SocketAddr>,
}

fn lost() -> Fail {
    let e = Error { retryable: true, ..error(Code::NoPhone, "The iPhone is not connected by USB, and it does not answer over Wi-Fi.") };
    Fail::Lost(e.user("Wake the iPhone and check that it is on the same Wi-Fi as this PC, or connect the cable."))
}

pub(crate) fn fail(e: Error) -> Fail {
    if e.code == Code::NoPhone { lost() } else { Fail::Final(e) }
}

impl Wifi {
    /// Looks for phones at the addresses `f` returns instead of asking the network. For tests.
    pub fn at(f: impl Fn() -> Vec<SocketAddr> + Send + Sync + 'static) -> Wifi {
        Wifi(Arc::new(Inner { fixed: Some(Box::new(f)), ..Inner::default() }))
    }

    /// Off also ends what goes on over Wi-Fi once nothing uses it.
    pub fn turn(&self, on: bool) {
        self.0.on.store(on, SeqCst);
        if !on {
            self.0.phones.lock().unwrap().clear();
        }
    }

    pub fn is_on(&self) -> bool {
        self.0.on.load(SeqCst)
    }

    fn place(&self, udid: &str) -> Arc<tokio::sync::Mutex<Place>> {
        self.0.phones.lock().unwrap().entry(udid.into()).or_default().clone()
    }

    pub(crate) fn forget(&self, udid: &str) {
        self.0.phones.lock().unwrap().remove(udid);
    }

    /// The link to this phone, made if there is none.
    pub(crate) async fn link(&self, udid: &str, records: &dyn Records) -> Result<Arc<Link>, Fail> {
        self.get(udid, records, true).await
    }

    /// Whether the phone answers now. Doesn't count as using its link.
    pub(crate) async fn answers(&self, udid: &str, records: &dyn Records) -> bool {
        let Ok(l) = self.get(udid, records, false).await else { return false };
        let ok = matches!(tokio::time::timeout(OPEN, l.session()).await, Ok(Ok(_)));
        if !ok {
            self.drop_link(udid, &l).await;
        }
        ok
    }

    async fn get(&self, udid: &str, records: &dyn Records, use_it: bool) -> Result<Arc<Link>, Fail> {
        let place = self.place(udid);
        // held while connecting, so that there is never a second link
        let mut p = place.lock().await;
        if let Some(l) = p.link.clone() {
            if use_it {
                p.used = Some(Instant::now());
            }
            return Ok(l);
        }
        let l = self.connect(udid, records, p.at).await?;
        // it may have been turned off in the meantime
        if !self.is_on() {
            return Err(lost());
        }
        p.at = Some(l.address());
        p.used = Some(Instant::now());
        p.link = Some(l.clone());
        drop(p);
        let place = Arc::downgrade(&place);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(IDLE / 2).await;
                let Some(place) = place.upgrade() else { return };
                let mut p = place.lock().await;
                let idle = p.used.is_none_or(|u| u.elapsed() > IDLE);
                match &p.link {
                    Some(l) if idle && Arc::strong_count(l) == 1 => p.link = None,
                    Some(_) => continue,
                    None => {}
                }
                return;
            }
        });
        Ok(l)
    }

    /// `l` failed: the next [`Wifi::link`] looks for the phone again.
    pub(crate) async fn drop_link(&self, udid: &str, l: &Arc<Link>) {
        let place = self.place(udid);
        let mut p = place.lock().await;
        if p.link.as_ref().is_some_and(|x| Arc::ptr_eq(x, l)) {
            p.link = None;
        }
    }

    async fn connect(&self, udid: &str, records: &dyn Records, last: Option<SocketAddr>) -> Result<Arc<Link>, Fail> {
        // iOS keeps at most a few records per phone, so few logins are tried
        let known = records.load(udid);
        let parse = |b: &Vec<u8>| Record::parse(b).ok();
        let mut why = None;
        let mut r = Err(lost());
        if known.iter().any(|b| parse(b).is_some()) {
            r = match last {
                Some(at) => self.attempt(at, udid, &known, &mut why).await,
                None => Err(lost()),
            };
            if r.is_err() {
                for at in self.look(&known).await {
                    r = self.attempt(at, udid, &known, &mut why).await;
                    if r.is_ok() {
                        break;
                    }
                }
            }
        }
        known.into_iter().for_each(|mut b| usb::lockdown::wipe(&mut b));
        r.map_err(|e| why.map_or(e, Fail::Final))
    }

    /// Where the phone of these records may be, likeliest first.
    async fn look(&self, known: &[Vec<u8>]) -> Vec<SocketAddr> {
        if let Some(f) = &self.0.fixed {
            return f();
        }
        let records: Vec<Record> = known.iter().filter_map(|b| Record::parse(b).ok()).collect();
        let found = browse(BROWSE).await;
        let rated = found.iter().filter_map(|f| Some((f.addr?, rate(records.iter().map(|r| f.matches(r)))?)));
        order(rated.collect()).into_iter().map(|ip| (ip, PORT).into()).collect()
    }

    async fn attempt(&self, at: SocketAddr, udid: &str, known: &[Vec<u8>], why: &mut Option<Error>) -> Result<Arc<Link>, Fail> {
        for r in known.iter().filter_map(|b| Record::parse(b).ok()) {
            match tokio::time::timeout(OPEN, Link::open_at(at, r)).await {
                Ok(Ok(l)) if l.udid() == udid => return Ok(Arc::new(l)),
                // another phone of this PC
                Ok(Ok(_)) => break,
                Ok(Err(e)) if e.code == Code::NoPhone => break,
                // anybody may answer at an address, so this is only the reason if no other works
                Ok(Err(e)) => *why = Some(e),
                Err(_) => break,
            }
        }
        Err(lost())
    }
}

/// Over all records. None: certainly not.
fn rate(m: impl Iterator<Item = Option<bool>>) -> Option<bool> {
    m.fold(None, |best, m| match m {
        Some(true) => Some(true),
        None => best.or(Some(false)),
        Some(false) => best,
    })
}

fn order<A>(mut v: Vec<(A, bool)>) -> Vec<A> {
    v.sort_by_key(|(_, sure)| !sure);
    let sure = v.iter().filter(|(_, s)| *s).count();
    v.into_iter().take(sure.min(8) + GUESSES).map(|(a, _)| a).collect()
}

/// A connection that keeps its link, and with it the heartbeat, alive.
pub(crate) struct Held {
    pub s: Stream,
    pub _link: Arc<Link>,
}

impl std::fmt::Debug for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Held")
    }
}

impl AsyncRead for Held {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, b: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.s).poll_read(cx, b)
    }
}

impl AsyncWrite for Held {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, b: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.s).poll_write(cx, b)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.s).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.s).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sure_ones_first_and_few_guesses() {
        assert_eq!(rate([Some(false), None, Some(true)].into_iter()), Some(true));
        assert_eq!(rate([Some(false), None].into_iter()), Some(false));
        assert_eq!(rate([Some(false)].into_iter()), None);
        let mut v: Vec<(u32, bool)> = (0..60).map(|i| (i, false)).collect();
        v[40].1 = true;
        assert_eq!(order(v), [40, 0, 1, 2, 3, 4, 5]);
    }
}
