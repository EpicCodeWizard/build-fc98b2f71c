//! Taking a name at the relay, once.

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::keys::{self, Hash};
use crate::net::Relay;

const ANSWER: Duration = Duration::from_secs(20);

#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// Wrong, used or too old.
    Invitation,
    Taken,
    /// Its form, or a reserved word.
    Name,
    /// After so many seconds, if the relay said it.
    Later(Option<u64>),
    /// It may have worked: the same again is safe.
    NoAnswer(String),
    Other(String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::Invitation => write!(f, "The relay doesn't take this invitation: it is wrong, used or too old."),
            Refused::Taken => write!(f, "This name is not available."),
            Refused::Name => write!(f, "The relay doesn't allow this name."),
            Refused::Later(Some(s)) => write!(f, "The relay takes no registration now. Try again in {} min.", s.div_ceil(60).max(1)),
            Refused::Later(None) => write!(f, "The relay takes no registration now. Try again later."),
            Refused::NoAnswer(e) => write!(f, "The relay did not answer: {e}."),
            Refused::Other(e) => write!(f, "The relay gave an answer this version doesn't know: {e}."),
        }
    }
}

/// The same request again after a lost answer is fine.
pub async fn register(relay: &Relay, name: &str, invitation: &str, client: &Hash, pc: &Hash) -> Result<(), Refused> {
    if !keys::name_fits(name) {
        return Err(Refused::Name);
    }
    if !keys::is(keys::INVITATION, invitation) {
        return Err(Refused::Invitation);
    }
    let ask = format!(
        "POST /register HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {invitation}\r\nX-Relay-Protocol: 1\r\nX-Relay-Name: {name}\r\nX-Relay-Client-Hash: {}\r\nX-Relay-PC-Hash: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        relay.host(),
        keys::hex(client),
        keys::hex(pc)
    );
    let go = async {
        let mut s = relay.open().await?;
        s.write_all(ask.as_bytes()).await.map_err(|e| e.to_string())?;
        s.flush().await.map_err(|e| e.to_string())?;
        // the head is all that counts
        let mut b = Vec::new();
        while !b.windows(4).any(|w| w == b"\r\n\r\n") {
            let mut p = [0u8; 1024];
            match s.read(&mut p).await.map_err(|e| e.to_string())? {
                0 => return Err("it closed the connection".to_string()),
                n if b.len() + n <= 16 << 10 => b.extend(&p[..n]),
                _ => return Err("its answer is too long".into()),
            }
        }
        Ok(String::from_utf8_lossy(&b).into_owned())
    };
    let head = tokio::time::timeout(ANSWER, go).await.map_err(|_| Refused::NoAnswer("it took too long".into()))?.map_err(Refused::NoAnswer)?;
    judge(&head)
}

fn judge(head: &str) -> Result<(), Refused> {
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap_or_default();
    let status = first.strip_prefix("HTTP/1.").and_then(|l| l.split(' ').nth(1)).and_then(|s| s.parse::<u16>().ok());
    let after = lines.filter_map(|l| l.split_once(':')).find(|(n, _)| n.eq_ignore_ascii_case("retry-after")).and_then(|(_, v)| v.trim().parse().ok());
    match status {
        Some(200) => Ok(()),
        Some(401) => Err(Refused::Invitation),
        Some(409) => Err(Refused::Taken),
        Some(422) => Err(Refused::Name),
        Some(429 | 503) => Err(Refused::Later(after)),
        // in front of the relay: nothing was decided
        Some(502 | 504) => Err(Refused::NoAnswer("it can't be reached".into())),
        Some(s) => Err(Refused::Other(s.to_string())),
        None => Err(Refused::Other("not HTTP".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers() {
        let j = |s: &str| judge(&format!("HTTP/1.1 {s}\r\n\r\n"));
        assert_eq!(j("200 OK"), Ok(()));
        assert_eq!(j("401 Unauthorized"), Err(Refused::Invitation));
        assert_eq!(j("409 Conflict"), Err(Refused::Taken));
        assert_eq!(j("422 x"), Err(Refused::Name));
        assert_eq!(j("429 x\r\nretry-after: 90"), Err(Refused::Later(Some(90))));
        assert!(matches!(j("502 x"), Err(Refused::NoAnswer(_))));
        for odd in ["302 Found\r\nLocation: https://elsewhere.test", "xx", ""] {
            assert!(matches!(j(odd), Err(Refused::Other(_))), "{odd}");
        }
        assert!(matches!(judge("SSH-2.0"), Err(Refused::Other(_))));
    }
}
