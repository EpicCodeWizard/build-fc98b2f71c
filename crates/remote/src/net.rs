//! Reaching the relay.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, RootCertStore};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;

/// For the connection with its encryption.
pub(crate) const REACH: Duration = Duration::from_secs(15);

pub(crate) trait Wire: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Wire for T {}

/// Where the relay is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Relay {
    host: String,
    port: u16,
    /// Off only for one on this PC itself, for tests.
    tls: bool,
}

impl Relay {
    /// `relay.example` or `https://relay.example`.
    pub fn parse(s: &str) -> Result<Relay, String> {
        let s = s.trim().trim_end_matches('/');
        let (tls, rest) = match s.split_once("://") {
            Some(("https", r)) => (true, r),
            Some(("http", r)) => (false, r),
            Some(_) => return Err("the relay's address starts with https://".into()),
            None => (true, s),
        };
        let (host, port) = match rest.rsplit_once(':') {
            Some((h, p)) => (h, p.parse().map_err(|_| "the relay's address has a port that is no number".to_string())?),
            None => (rest, if tls { 443 } else { 80 }),
        };
        let host = host.to_ascii_lowercase();
        if host.is_empty() || host.len() > 253 || !host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') {
            return Err("this is not the address of a relay: it looks like relay.example".into());
        }
        if !tls && host != "127.0.0.1" {
            return Err("without encryption the keys could be read on the way: the relay's address has to start with https://".into());
        }
        Ok(Relay { host, port, tls })
    }

    /// As it stands in a request's `Host`.
    pub fn host(&self) -> String {
        if self.port == if self.tls { 443 } else { 80 } { self.host.clone() } else { format!("{}:{}", self.host, self.port) }
    }

    pub fn address(&self) -> String {
        format!("{}://{}", if self.tls { "https" } else { "http" }, self.host())
    }

    pub(crate) fn link(&self) -> String {
        format!("{}://{}/link", if self.tls { "wss" } else { "ws" }, self.host())
    }

    pub(crate) async fn open(&self) -> Result<Box<dyn Wire>, String> {
        let go = async {
            let s = TcpStream::connect((self.host.as_str(), self.port)).await.map_err(|e| e.to_string())?;
            let _ = s.set_nodelay(true);
            if !self.tls {
                return Ok(Box::new(s) as Box<dyn Wire>);
            }
            let name = ServerName::try_from(self.host.clone()).map_err(|e| e.to_string())?;
            let s = tokio_rustls::TlsConnector::from(CONFIG.clone()?).connect(name, s).await.map_err(|e| e.to_string())?;
            Ok(Box::new(s) as Box<dyn Wire>)
        };
        tokio::time::timeout(REACH, go).await.map_err(|_| "no answer".to_string())?
    }
}

/// With the authorities that browsers trust, not those added to this PC: a program that opens encrypted connections here
/// would see the keys.
// ring knows no key exchange that withstands quantum computers; the other crates here use it, too
#[allow(deprecated)]
static CONFIG: LazyLock<Result<Arc<ClientConfig>, String>> = LazyLock::new(|| {
    let roots = RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    let c = ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider())).with_safe_default_protocol_versions().map_err(|e| e.to_string())?;
    Ok(Arc::new(c.with_root_certificates(roots).with_no_client_auth()))
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        for (s, a) in [("relay.test", "https://relay.test"), (" https://Relay.Test/ ", "https://relay.test"), ("https://relay.test:8443", "https://relay.test:8443"), ("http://127.0.0.1:9", "http://127.0.0.1:9")] {
            let r = Relay::parse(s).unwrap();
            assert_eq!(r.address(), a);
            assert_eq!(Relay::parse(&r.address()).unwrap(), r);
        }
        assert_eq!(Relay::parse("relay.test").unwrap().link(), "wss://relay.test/link");
        for bad in ["", "http://relay.test", "http://127.0.0.1.relay.test", "ftp://x", "a/b", "a b", "user@relay.test", "relay.test:x", "https://"] {
            assert!(Relay::parse(bad).is_err(), "{bad}");
        }
        assert!(CONFIG.is_ok());
        // written as it is kept, or a PC would seem to be registered elsewhere
        assert!(crate::RELAY.is_none_or(|r| Relay::parse(r).unwrap().address() == r && r.starts_with("https://")));
    }
}
