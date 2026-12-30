//! Device services over Wi-Fi: the classic lockdownd on TCP 62078, which iOS 17 to 27 still answer
//! on for a PC the phone trusts. There is no way to become trusted over the network: that takes a
//! cable once, and `EnableWifiConnections` ([`DOMAIN`], [`SWITCH`]) set to true over that cable.
//!
//! [`browse`] finds phones, [`Found::matches`] tells whether one can be ours, [`Link`] talks to it.
//! Its streams carry what `idevice`'s clients speak.
//!
//! - iOS hides behind a changing Wi-Fi address since 26.4, so an advert names the PCs a phone
//!   trusts instead: `authTag = HMAC-SHA256(HKDF-SHA512(HostID), identifier)[..8]`.
//! - A phone drops the services of a network host that doesn't answer `com.apple.mobile.heartbeat`.
//!   It judges the host, not the connection, so there must be one [`Link`] per phone, kept for as
//!   long as any of its services is in use.
//! - `com.apple.pcapd` is refused over the network. Developer services need a RemotePairing tunnel
//!   and Developer Mode; they are not here.
//! - Over a cable nobody can stand in for the phone. Here anyone could, so the phone has to prove
//!   the key in the pair record's device certificate before it hears anything.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::time::Duration;

use base64::Engine;
use hmac::{Hmac, Mac};
use plist::{Dictionary, Value};
use proto::{Code, Error, Result};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, SignatureScheme};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::time::timeout;

use crate::dns::{CLASS_IN, Message, Question, RData, T_PTR, T_TXT};
use crate::ifaces;

pub const PORT: u16 = 62078;
/// The lockdown value to set over the cable: domain and key. `true` takes effect at once.
pub const DOMAIN: &str = "com.apple.mobile.wireless_lockdown";
pub const SWITCH: &str = "EnableWifiConnections";
const SERVICE: &str = "_apple-mobdev2._tcp.local";
const HEARTBEAT: &str = "com.apple.mobile.heartbeat";
const LABEL: &str = "iphone-mcp";
const ANSWER: Duration = Duration::from_secs(10);
/// Before the phone has proved who it is, and after.
const SMALL: usize = 16 << 10;
const LARGE: usize = 1 << 20;

pub trait Io: AsyncRead + AsyncWrite + Unpin + Send + Sync + std::fmt::Debug {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + Sync + std::fmt::Debug> Io for T {}
/// An open connection to a service, or a lockdown session.
pub type Stream = Box<dyn Io>;

/// A phone that announced itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub addr: Option<Ipv4Addr>,
    /// The Wi-Fi address in the advert, which is made up when the network has a private address.
    pub mac: String,
    identifier: Option<Vec<u8>>,
    tags: Vec<Vec<u8>>,
}

fn auth_tag(host_id: &str, identifier: &[u8]) -> [u8; 8] {
    let mut key = [0u8; 32];
    hkdf::Hkdf::<sha2::Sha512>::new(None, host_id.as_bytes()).expand(&[], &mut key).expect("a valid length");
    let mut m = Hmac::<sha2::Sha256>::new_from_slice(&key).expect("any key length will do");
    m.update(identifier);
    m.finalize().into_bytes()[..8].try_into().expect("eight of 32")
}

impl Found {
    /// Whether this can be the phone that `r` is for. None: the advert doesn't tell, so try it.
    /// All phones of one PC may share its host id: only [`Link::open`] is sure.
    pub fn matches(&self, r: &Record) -> Option<bool> {
        match &self.identifier {
            Some(i) if !self.tags.is_empty() => Some(self.tags.iter().any(|t| t[..] == auth_tag(&r.host_id, i))),
            _ if self.mac.is_empty() || r.wifi_mac.is_empty() => None,
            // a made-up address says nothing
            _ if self.mac.eq_ignore_ascii_case(&r.wifi_mac) => Some(true),
            _ => None,
        }
    }

    fn read(name: &str, txt: &[Vec<u8>]) -> Found {
        let mut f = Found { mac: name.split_once('@').map(|(m, _)| m.to_owned()).unwrap_or_default(), ..Found::default() };
        for t in txt {
            let Some(i) = t.iter().position(|b| *b == b'=') else { continue };
            let (k, v) = (&t[..i], &t[i + 1..]);
            if k == b"identifier" {
                f.identifier = Some(v.to_vec());
            } else if k == b"authTag" || k.starts_with(b"authTag#") {
                f.tags.extend(base64::engine::general_purpose::STANDARD.decode(v.trim_ascii()).ok().filter(|t| t.len() == 8));
            }
        }
        f
    }
}

/// Phones on the networks this PC is on that let a trusted PC in over Wi-Fi. A phone that sleeps
/// may not answer.
pub async fn browse(wait: Duration) -> Vec<Found> {
    let mut all = tokio::task::JoinSet::new();
    for i in ifaces::choose(&ifaces::list()) {
        all.spawn(async move {
            let Ok(s) = asker(i.ip) else { return Vec::new() };
            ask(&s, ([224, 0, 0, 251], 5353).into(), wait, &|ip| i.holds(ip)).await
        });
    }
    all.join_all().await.into_iter().flatten().collect()
}

fn asker(ip: Ipv4Addr) -> std::io::Result<UdpSocket> {
    let s = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::DGRAM, None)?;
    s.bind(&SocketAddr::from((ip, 0)).into())?;
    s.set_multicast_if_v4(&ip)?;
    s.set_multicast_ttl_v4(255)?;
    s.set_nonblocking(true)?;
    UdpSocket::from_std(s.into())
}

/// Asks from a port of its own, so phones answer to that port and nothing has to listen on 5353.
async fn ask(s: &UdpSocket, to: SocketAddr, wait: Duration, neighbour: &(dyn Fn(Ipv4Addr) -> bool + Sync)) -> Vec<Found> {
    let q = |name: &str, qtype| Message { questions: vec![Question { name: name.into(), qtype, qclass: CLASS_IN | 0x8000 }], ..Default::default() }.encode();
    let ptr = q(SERVICE, T_PTR);
    let _ = s.send_to(&ptr, to).await;
    let mut out: Vec<Found> = Vec::new();
    let mut again = tokio::time::interval_at(tokio::time::Instant::now() + wait / 3, wait.max(Duration::from_millis(3)) / 3);
    let end = tokio::time::sleep(wait);
    tokio::pin!(end);
    let mut buf = vec![0; 9000];
    // one packet can name hundreds of phones
    let mut asked: Vec<String> = Vec::new();
    loop {
        let (n, from) = tokio::select! {
            _ = &mut end => return out,
            _ = again.tick() => {
                let _ = s.send_to(&ptr, to).await;
                continue;
            }
            Ok(r) = s.recv_from(&mut buf) => r,
        };
        let SocketAddr::V4(from) = from else { continue };
        let Ok(m) = Message::decode(&buf[..n]) else { continue };
        if !neighbour(*from.ip()) {
            continue;
        }
        let here = |name: &str| name.to_ascii_lowercase().ends_with(SERVICE) && name.len() > SERVICE.len();
        for r in m.answers.iter().chain(&m.additional) {
            match &r.data {
                RData::Txt(t) if here(&r.name) => {
                    // the phone itself answers, so it is where the answer came from
                    let f = Found { addr: Some(*from.ip()), ..Found::read(&r.name, t) };
                    if !out.iter().any(|o| o.addr == f.addr) && out.len() < 64 {
                        out.push(f);
                    }
                }
                RData::Ptr(name) if here(name) && !out.iter().any(|o| o.addr == Some(*from.ip())) => {
                    if asked.len() >= 64 || asked.iter().filter(|a| *a == name).count() >= 3 {
                        continue;
                    }
                    asked.push(name.clone());
                    let _ = s.send_to(&q(name, T_TXT), to).await;
                }
                _ => {}
            }
        }
    }
}

/// The parts of a pair record that are needed here. Wiped when dropped, and never printed.
pub struct Record {
    host_id: String,
    system_buid: String,
    wifi_mac: String,
    host_cert: Vec<u8>,
    host_key: Vec<u8>,
    device_cert: Vec<u8>,
}

impl Drop for Record {
    fn drop(&mut self) {
        for b in &mut self.host_key {
            // SAFETY: a byte of our own buffer
            unsafe { std::ptr::write_volatile(b, 0) };
        }
    }
}

fn unreadable() -> Error {
    Error::new(Code::NotTrusted, "This PC's pair record for the iPhone is incomplete.").user("Connect the iPhone with a cable once and tap Trust.")
}

impl Record {
    /// A property list as usbmux keeps it.
    pub fn parse(b: &[u8]) -> Result<Record> {
        let d = plist::from_bytes::<Dictionary>(b).map_err(|_| unreadable())?;
        let text = |k: &str| d.get(k).and_then(Value::as_string).unwrap_or_default().to_owned();
        let data = |k: &str| d.get(k).and_then(Value::as_data).unwrap_or_default().to_vec();
        let r = Record {
            host_id: text("HostID"),
            system_buid: text("SystemBUID"),
            wifi_mac: text("WiFiMACAddress"),
            host_cert: data("HostCertificate"),
            host_key: data("HostPrivateKey"),
            device_cert: data("DeviceCertificate"),
        };
        let whole = ![&r.host_cert, &r.host_key, &r.device_cert].iter().any(|b| b.is_empty()) && !r.host_id.is_empty();
        whole.then_some(r).ok_or_else(unreadable)
    }

    #[allow(deprecated)] // the USB side's provider too: phones know nothing post-quantum
    fn tls(&self) -> Option<ClientConfig> {
        let device = CertificateDer::from_pem_slice(&self.device_cert).ok()?;
        let proof = Arc::new(Proof(public_key(&device)?.to_vec()));
        let host = CertificateDer::from_pem_slice(&self.host_cert).ok()?;
        let key = PrivateKeyDer::from_pem_slice(&self.host_key).ok()?;
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS12, &rustls::version::TLS13])
            .ok()?
            .dangerous()
            .with_custom_certificate_verifier(proof)
            .with_client_auth_cert(vec![host], key)
            .ok()
    }
}

/// One DER element: tag, contents, what follows.
fn der(b: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = b.split_first()?;
    let (&n, rest) = rest.split_first()?;
    let (len, rest) = if n < 0x80 {
        (n as usize, rest)
    } else {
        let k = (n & 0x7f) as usize;
        if !(1..=3).contains(&k) {
            return None;
        }
        let (l, rest) = rest.split_at_checked(k)?;
        (l.iter().fold(0, |a, b| a << 8 | *b as usize), rest)
    };
    let (v, rest) = rest.split_at_checked(len)?;
    Some((tag, v, rest))
}

/// The SubjectPublicKeyInfo of a certificate. By hand: a phone's own certificates are not always
/// ones that a strict reader takes.
fn public_key(cert: &[u8]) -> Option<&[u8]> {
    let (0x30, cert, _) = der(cert)? else { return None };
    let (0x30, mut b, _) = der(cert)? else { return None };
    if b.first() == Some(&0xa0) {
        b = der(b)?.2;
    }
    // serial, signature algorithm, issuer, validity, subject
    for _ in 0..5 {
        b = der(b)?.2;
    }
    let (0x30, _, rest) = der(b)? else { return None };
    Some(&b[..b.len() - rest.len()])
}

/// Takes nobody but the holder of this key (a SubjectPublicKeyInfo). A phone's is always RSA.
#[derive(Debug)]
struct Proof(Vec<u8>);

impl Proof {
    fn signed(&self, message: &[u8], s: &DigitallySignedStruct) -> Option<HandshakeSignatureValid> {
        use ring::signature as r;
        let alg: &dyn r::VerificationAlgorithm = match s.scheme {
            SignatureScheme::RSA_PKCS1_SHA256 => &r::RSA_PKCS1_2048_8192_SHA256,
            SignatureScheme::RSA_PKCS1_SHA384 => &r::RSA_PKCS1_2048_8192_SHA384,
            SignatureScheme::RSA_PKCS1_SHA512 => &r::RSA_PKCS1_2048_8192_SHA512,
            SignatureScheme::RSA_PSS_SHA256 => &r::RSA_PSS_2048_8192_SHA256,
            SignatureScheme::RSA_PSS_SHA384 => &r::RSA_PSS_2048_8192_SHA384,
            SignatureScheme::RSA_PSS_SHA512 => &r::RSA_PSS_2048_8192_SHA512,
            _ => return None,
        };
        let (_, spki, _) = der(&self.0)?;
        let (_, _, bits) = der(spki)?;
        let (0x03, key, _) = der(bits)? else { return None };
        r::UnparsedPublicKey::new(alg, key.strip_prefix(&[0])?).verify(message, s.signature()).ok()?;
        Some(HandshakeSignatureValid::assertion())
    }
}

impl ServerCertVerifier for Proof {
    fn verify_server_cert(&self, cert: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> std::result::Result<ServerCertVerified, rustls::Error> {
        // names and dates mean nothing here: the key is the phone's or it is not
        match public_key(cert) {
            Some(k) if k == self.0 => Ok(ServerCertVerified::assertion()),
            _ => Err(CertificateError::ApplicationVerificationFailure.into()),
        }
    }

    fn verify_tls12_signature(&self, m: &[u8], _: &CertificateDer<'_>, s: &DigitallySignedStruct) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        self.signed(m, s).ok_or(CertificateError::BadSignature.into())
    }

    fn verify_tls13_signature(&self, m: &[u8], _: &CertificateDer<'_>, s: &DigitallySignedStruct) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        self.signed(m, s).ok_or(CertificateError::BadSignature.into())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        use SignatureScheme as S;
        vec![S::RSA_PSS_SHA256, S::RSA_PSS_SHA384, S::RSA_PSS_SHA512, S::RSA_PKCS1_SHA256, S::RSA_PKCS1_SHA384, S::RSA_PKCS1_SHA512]
    }
}

fn lost() -> Error {
    Error { retryable: true, ..Error::new(Code::NoPhone, "The iPhone doesn't answer over Wi-Fi.") }
}

async fn send(s: &mut Stream, d: Dictionary) -> std::io::Result<()> {
    let mut b = vec![0; 4];
    Value::Dictionary(d).to_writer_xml(&mut b).map_err(std::io::Error::other)?;
    let n = (b.len() - 4) as u32;
    b[..4].copy_from_slice(&n.to_be_bytes());
    s.write_all(&b).await?;
    s.flush().await
}

/// Whether this unfolds to no more than an answer needs. Before the phone has proved who it is, a
/// few hundred bytes could otherwise become gigabytes.
fn flat(b: &[u8]) -> bool {
    if !b.starts_with(b"bplist00") {
        return b.windows(5).filter(|w| w == b"<dict" || w == b"<arra").count() <= 1;
    }
    crate::protocol::plistv::bounded(b)
}

async fn recv(s: &mut Stream, most: usize) -> std::io::Result<Dictionary> {
    let n = s.read_u32().await? as usize;
    if n > most {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let mut b = vec![0; n];
    s.read_exact(&mut b).await?;
    if most <= SMALL && !flat(&b) {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    plist::from_bytes(&b).map_err(|_| std::io::ErrorKind::InvalidData.into())
}

async fn request(s: &mut Stream, what: &str, more: Vec<(&str, Value)>, most: usize) -> Result<Dictionary> {
    let mut d = crate::protocol::plistv::dict(more);
    d.insert("Label".into(), LABEL.into());
    d.insert("Request".into(), what.into());
    let r = timeout(ANSWER, async {
        send(s, d).await?;
        recv(s, most).await
    });
    let r = r.await.map_err(|_| lost())?.map_err(|_| lost())?;
    match r.get("Error").and_then(Value::as_string) {
        None => Ok(r),
        Some("PasswordProtected") => Err(Error::new(Code::PhoneLocked, "The iPhone is locked.").user("Unlock the iPhone.")),
        Some("InvalidHostID" | "InvalidPairRecord" | "NotPaired") => {
            Err(Error::new(Code::NotTrusted, "The iPhone does not trust this PC.").user("Connect the iPhone with a cable once and tap Trust."))
        }
        Some("InvalidService") => Err(Error { retryable: false, ..Error::new(Code::DeviceError, "This iPhone does not offer that service over Wi-Fi.") }),
        Some(e) => {
            let e: String = e.chars().filter(|c| c.is_ascii_alphanumeric()).take(40).collect();
            Err(Error { retryable: false, ..Error::new(Code::DeviceError, format!("The iPhone reported an error: {e}.")) })
        }
    }
}

/// A trusted phone at an address. Dropping it ends the services started through it.
pub struct Link {
    at: SocketAddr,
    record: Record,
    tls: tokio_rustls::TlsConnector,
    udid: String,
    heart: tokio::sync::Mutex<Option<Heart>>,
}

struct Heart {
    task: tokio::task::JoinHandle<()>,
    beats: Arc<AtomicBool>,
}

impl Drop for Heart {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Link {
    /// Connects, has the phone prove who it is, and asks for its UDID.
    pub async fn open(addr: Ipv4Addr, record: Record) -> Result<Link> {
        Link::open_at((addr, PORT).into(), record).await
    }

    /// [`Link::open`] where lockdownd is not on its usual port.
    pub async fn open_at(at: SocketAddr, record: Record) -> Result<Link> {
        let tls = Arc::new(record.tls().ok_or_else(unreadable)?).into();
        let mut l = Link { at, record, tls, udid: String::new(), heart: Default::default() };
        let mut s = l.session().await?.0;
        let v = request(&mut s, "GetValue", vec![("Key", "UniqueDeviceID".into())], LARGE).await?;
        l.udid = v.get("Value").and_then(Value::as_string).unwrap_or_default().to_owned();
        Ok(l)
    }

    /// Compare it with the phone that is wanted: one PC's phones can't be told apart before.
    pub fn udid(&self) -> &str {
        &self.udid
    }

    pub fn address(&self) -> SocketAddr {
        self.at
    }

    async fn connect(&self, port: u16) -> Result<TcpStream> {
        let s = timeout(ANSWER, TcpStream::connect((self.at.ip(), port))).await.map_err(|_| lost())?.map_err(|_| lost())?;
        let _ = s.set_nodelay(true);
        let alive = socket2::TcpKeepalive::new().with_time(Duration::from_secs(10)).with_interval(Duration::from_secs(5));
        let _ = socket2::SockRef::from(&s).set_tcp_keepalive(&alive);
        Ok(s)
    }

    /// A new lockdown session, encrypted, and its session id.
    pub async fn session(&self) -> Result<(Stream, Option<String>)> {
        let mut tcp: Stream = Box::new(self.connect(self.at.port()).await?);
        let who = vec![("HostID", self.record.host_id.clone().into()), ("SystemBUID", self.record.system_buid.clone().into())];
        let r = request(&mut tcp, "StartSession", who, SMALL).await?;
        if r.get("EnableSessionSSL").and_then(Value::as_boolean) != Some(true) {
            return Err(Error { retryable: false, ..Error::new(Code::DeviceError, "The iPhone does not offer an encrypted connection.") });
        }
        let id = r.get("SessionID").and_then(Value::as_string).map(str::to_owned);
        Ok((self.secure(tcp).await?, id))
    }

    async fn secure(&self, s: Stream) -> Result<Stream> {
        let name = ServerName::try_from("iphone").expect("a valid name");
        match timeout(ANSWER, self.tls.connect(name, s)).await {
            Ok(Ok(s)) => Ok(Box::new(s)),
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::InvalidData => {
                Err(Error { retryable: false, ..Error::new(Code::NotTrusted, "What answers at the iPhone's address could not prove that it is the iPhone.") })
            }
            _ => Err(lost()),
        }
    }

    /// An open connection to a service.
    pub async fn service(&self, name: &str) -> Result<Stream> {
        let mut heart = self.heart.lock().await;
        if !heart.as_ref().is_some_and(|h| h.beats.load(SeqCst)) {
            *heart = None;
            let s = self.start(HEARTBEAT).await?;
            let beats = Arc::new(AtomicBool::new(true));
            *heart = Some(Heart { task: tokio::spawn(beat(s, beats.clone())), beats });
        }
        drop(heart);
        self.start(name).await
    }

    async fn start(&self, name: &str) -> Result<Stream> {
        let (mut s, _) = self.session().await?;
        let r = request(&mut s, "StartService", vec![("Service", name.into())], LARGE).await?;
        let port = r.get("Port").and_then(Value::as_unsigned_integer).and_then(|p| u16::try_from(p).ok()).ok_or_else(lost)?;
        let tcp = Box::new(self.connect(port).await?);
        // a service without TLS would be one that anybody can stand in for
        if r.get("EnableServiceSSL").and_then(Value::as_boolean) != Some(true) {
            return Err(Error { retryable: false, ..Error::new(Code::DeviceError, "The iPhone offers that service only unencrypted.") });
        }
        self.secure(tcp).await
    }
}

async fn beat(mut s: Stream, beats: Arc<AtomicBool>) {
    while recv(&mut s, SMALL).await.is_ok() && send(&mut s, crate::protocol::plistv::dict(vec![("Command", "Polo".into())])).await.is_ok() {}
    beats.store(false, SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dns::{Record as Rr, T_A, T_SRV};
    use std::sync::Mutex;
    use std::sync::atomic::AtomicU32;

    #[test]
    fn advert_names_the_pc() {
        // computed with Python's hmac and hashlib
        assert_eq!(auth_tag("30142955-444094379208051516", b"abcdefgh"), TAG);
        let b64 = base64::engine::general_purpose::STANDARD.encode(TAG);
        let txt: Vec<Vec<u8>> = vec![b"identifier=abcdefgh".to_vec(), b"authTag=AAAAAAAAAAA=".to_vec(), format!("authTag#1={b64}").into(), b"junk".to_vec()];
        let f = Found::read("aa:bb:cc:dd:ee:ff@fe80::1._apple-mobdev2._tcp.local", &txt);
        let r = |id: &str, mac: &str| Record { host_id: id.into(), system_buid: String::new(), wifi_mac: mac.into(), host_cert: vec![], host_key: vec![], device_cert: vec![] };
        assert_eq!(f.matches(&r("30142955-444094379208051516", "")), Some(true));
        assert_eq!(f.matches(&r("OTHER", "AA:BB:CC:DD:EE:FF")), Some(false));
        let old = Found::read("aa:bb:cc:dd:ee:ff@fe80::1._apple-mobdev2._tcp.local", &[]);
        assert_eq!(old.matches(&r("x", "AA:BB:CC:DD:EE:FF")), Some(true));
        assert_eq!(old.matches(&r("x", "11:22:33:44:55:66")), None);
    }

    const TAG: [u8; 8] = [0x84, 0xef, 0x9c, 0xb6, 0x16, 0x26, 0x36, 0x1c];

    const RSA: &str = include_str!("../tests/data/test_only_rsa.pem");

    struct Mock {
        record: Vec<u8>,
        port: u16,
        polos: Arc<AtomicU32>,
        asked: Arc<Mutex<Vec<String>>>,
    }

    fn pem_record(host: &rcgen::CertifiedKey<rcgen::KeyPair>, device: &str) -> Vec<u8> {
        let d = crate::protocol::plistv::dict(vec![
            ("HostID", "HOST".into()),
            ("SystemBUID", "BUID".into()),
            ("WiFiMACAddress", "aa:bb:cc:dd:ee:ff".into()),
            ("HostCertificate", Value::Data(host.cert.pem().into())),
            ("HostPrivateKey", Value::Data(host.signing_key.serialize_pem().into())),
            ("DeviceCertificate", Value::Data(device.into())),
        ]);
        let mut b = Vec::new();
        Value::Dictionary(d).to_writer_xml(&mut b).unwrap();
        b
    }

    /// A lockdownd with a heartbeat and an echo service, on ports of its own.
    #[allow(deprecated)]
    async fn phone(key: &str, version: &'static rustls::SupportedProtocolVersion) -> Mock {
        let host = rcgen::generate_simple_self_signed(vec!["host".into()]).unwrap();
        let key = rcgen::KeyPair::from_pem(key).unwrap();
        let cert = rcgen::CertificateParams::new(vec!["device".into()]).unwrap().self_signed(&key).unwrap();
        let der = PrivateKeyDer::from_pem_slice(key.serialize_pem().as_bytes()).unwrap();
        let tls = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[version])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.der().clone()], der)
            .unwrap();
        let tls = tokio_rustls::TlsAcceptor::from(Arc::new(tls));
        let bind = async || tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (main, heart, echo) = (bind().await, bind().await, bind().await);
        let port = |l: &tokio::net::TcpListener| l.local_addr().unwrap().port();
        let (ports, polos, asked) = ((port(&heart), port(&echo)), Arc::new(AtomicU32::new(0)), Arc::new(Mutex::new(Vec::new())));
        let m = Mock { record: pem_record(&host, &cert.pem()), port: port(&main), polos: polos.clone(), asked: asked.clone() };
        let t = tls.clone();
        tokio::spawn(async move {
            while let Ok((s, _)) = heart.accept().await {
                let (t, polos) = (t.clone(), polos.clone());
                tokio::spawn(async move {
                    let mut s: Stream = Box::new(t.accept(s).await.unwrap());
                    loop {
                        send(&mut s, crate::protocol::plistv::dict(vec![("Command", "Marco".into()), ("Interval", Value::Integer(1.into()))])).await?;
                        assert_eq!(recv(&mut s, SMALL).await?["Command"].as_string(), Some("Polo"));
                        polos.fetch_add(1, SeqCst);
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    #[allow(unreachable_code)]
                    std::io::Result::Ok(())
                });
            }
        });
        let t = tls.clone();
        tokio::spawn(async move {
            while let Ok((s, _)) = echo.accept().await {
                let mut s: Stream = Box::new(t.accept(s).await.unwrap());
                let d = recv(&mut s, SMALL).await.unwrap();
                send(&mut s, d).await.unwrap();
            }
        });
        tokio::spawn(async move {
            while let Ok((s, _)) = main.accept().await {
                let (t, asked) = (tls.clone(), asked.clone());
                tokio::spawn(async move {
                    let mut s: Stream = Box::new(s);
                    while let Ok(r) = recv(&mut s, SMALL).await {
                        let text = |k: &str| r.get(k).and_then(Value::as_string).unwrap_or_default().to_owned();
                        let one = |k: &str, v: &str| crate::protocol::plistv::dict(vec![(k, v.into())]);
                        let a = match text("Request").as_str() {
                            "StartSession" if text("HostID") != "HOST" => one("Error", "InvalidHostID"),
                            "StartSession" => {
                                let mut a = one("SessionID", "S");
                                a.insert("EnableSessionSSL".into(), true.into());
                                send(&mut s, a).await.unwrap();
                                let Ok(up) = t.accept(s).await else { return };
                                s = Box::new(up);
                                continue;
                            }
                            "GetValue" => one("Value", "00008110-TEST"),
                            "StartService" => {
                                let name = text("Service");
                                asked.lock().unwrap().push(name.clone());
                                let port = match name.as_str() {
                                    HEARTBEAT => Some(ports.0),
                                    "echo" => Some(ports.1),
                                    _ => None,
                                };
                                match port {
                                    Some(p) => crate::protocol::plistv::dict(vec![("Port", Value::Integer(p.into())), ("EnableServiceSSL", true.into())]),
                                    None => one("Error", "InvalidService"),
                                }
                            }
                            _ => return,
                        };
                        send(&mut s, a).await.unwrap();
                    }
                });
            }
        });
        m
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap()
    }

    #[test]
    fn services_over_tls_with_a_heartbeat() {
        rt().block_on(async {
            for v in [&rustls::version::TLS12, &rustls::version::TLS13] {
                let p = phone(RSA, v).await;
                let l = Link::open_at(([127, 0, 0, 1], p.port).into(), Record::parse(&p.record).unwrap()).await.unwrap();
                assert_eq!(l.udid(), "00008110-TEST");
                assert!(p.asked.lock().unwrap().is_empty(), "values need no heartbeat");
                for _ in 0..2 {
                    let mut s = l.service("echo").await.unwrap();
                    send(&mut s, crate::protocol::plistv::dict(vec![("a", "b".into())])).await.unwrap();
                    assert_eq!(recv(&mut s, SMALL).await.unwrap()["a"].as_string(), Some("b"));
                }
                assert_eq!(*p.asked.lock().unwrap(), [HEARTBEAT, "echo", "echo"], "one heartbeat, and before the first service");
                while p.polos.load(SeqCst) < 3 {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
                let e = l.service("nope").await.unwrap_err();
                assert!(e.code == Code::DeviceError && !e.retryable);
            }
        });
    }

    #[test]
    fn an_impostor_hears_nothing() {
        rt().block_on(async {
            for v in [&rustls::version::TLS12, &rustls::version::TLS13] {
                let (p, other) = (phone(RSA, v).await, phone(include_str!("../tests/data/test_only_rsa_2.pem"), v).await);
                // our record is for `p`, but `other` sits at the address
                let e = Link::open_at(([127, 0, 0, 1], other.port).into(), Record::parse(&p.record).unwrap()).await.err().unwrap();
                assert_eq!(e.code, Code::NotTrusted);
                assert!(e.detail.contains("prove"), "{e:?}");
            }
            // the right certificate without its key
            let p = Proof(vec![0x30, 0]);
            assert!(p.signed(b"m", &dss()).is_none());
        });
    }

    fn dss() -> DigitallySignedStruct {
        use rustls::internal::msgs::codec::{Codec, Reader};
        let mut b = 0x0804u16.to_be_bytes().to_vec();
        b.extend([0, 1, 9]);
        DigitallySignedStruct::read(&mut Reader::init(&b)).unwrap()
    }

    #[test]
    fn distrust_and_silence_are_told_apart() {
        rt().block_on(async {
            let p = phone(RSA, &rustls::version::TLS13).await;
            let at = |port| SocketAddr::from(([127, 0, 0, 1], port));
            let mut r = Record::parse(&p.record).unwrap();
            r.host_id = "OTHER".into();
            assert_eq!(Link::open_at(at(p.port), r).await.err().unwrap().code, Code::NotTrusted);
            let gone = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
            let e = Link::open_at(at(gone), Record::parse(&p.record).unwrap()).await.err().unwrap();
            assert!(e.code == Code::NoPhone && e.retryable);
        });
        assert!(Record::parse(b"junk").is_err());
    }

    #[test]
    fn finds_a_phone_that_answers_in_two_steps() {
        rt().block_on(async {
            let phone = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let to = phone.local_addr().unwrap();
            let name = format!("aa:bb:cc:dd:ee:ff@fe80::1.{SERVICE}");
            let rr = |name: &str, rtype, data| Rr { name: name.into(), rtype, class: 1, ttl: 10, data };
            let n = name.clone();
            tokio::spawn(async move {
                let mut b = [0; 1500];
                loop {
                    let (k, from) = phone.recv_from(&mut b).await.unwrap();
                    let q = Message::decode(&b[..k]).unwrap();
                    let answers = match q.questions[0].qtype {
                        T_PTR => vec![rr(SERVICE, T_PTR, RData::Ptr(n.clone())), rr("x.local", T_A, RData::A(Ipv4Addr::new(9, 9, 9, 9))), rr("y.local", T_SRV, RData::Srv { priority: 0, weight: 0, port: 1, target: "x.local".into() })],
                        _ => vec![rr(&n, T_TXT, RData::Txt(vec![b"identifier=abc".to_vec()]))],
                    };
                    phone.send_to(b"junk", from).await.unwrap();
                    phone.send_to(&Message { flags: 0x8400, answers, ..Default::default() }.encode(), from).await.unwrap();
                }
            });
            let s = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let f = ask(&s, to, Duration::from_millis(300), &|_| true).await;
            assert_eq!(f.len(), 1);
            assert_eq!((f[0].addr, f[0].mac.as_str(), f[0].identifier.as_deref()), (Some(Ipv4Addr::LOCALHOST), "aa:bb:cc:dd:ee:ff", Some(&b"abc"[..])));
            assert!(ask(&s, to, Duration::from_millis(100), &|_| false).await.is_empty(), "not a neighbour");
        });
    }

    #[test]
    fn answers_before_the_proof_are_flat() {
        assert!(!flat(&crate::fuzz::bomb(30, 200)));
        assert!(!flat(&[&b"<plist><array>"[..], &b"<array>".repeat(2000)].concat()));
        let d = || Value::Dictionary(crate::protocol::plistv::dict(vec![("SessionID", "S".into()), ("EnableSessionSSL", true.into())]));
        let (mut xml, mut bin) = (Vec::new(), Vec::new());
        d().to_writer_xml(&mut xml).unwrap();
        d().to_writer_binary(&mut bin).unwrap();
        assert!(flat(&xml) && flat(&bin));
        let mut r = crate::fuzz::Rng(6);
        for i in 0..20_000 {
            let b = r.damage(if i % 2 == 0 { &bin } else { &xml });
            if flat(&b) {
                let _ = std::panic::catch_unwind(|| plist::from_bytes::<Dictionary>(&b).is_ok());
            }
        }
    }

    #[test]
    fn certificates_survive_damage() {
        let c = rcgen::generate_simple_self_signed(vec!["x".into()]).unwrap();
        let good = c.cert.der().to_vec();
        assert_eq!(public_key(&good).unwrap(), rcgen::PublicKeyData::subject_public_key_info(&c.signing_key));
        let mut r = crate::fuzz::Rng(5);
        for _ in 0..20_000 {
            let _ = public_key(&r.damage(&good));
        }
    }
}
