//! `idevice` allocates whatever length a property list frame claims. This socket sits below it and
//! fails the read instead when the claim is absurd.

use std::io;
use std::pin::Pin;
use std::task::{ready, Context, Poll};

use idevice::ReadWrite;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// A phone with every app and full icon data stays far below this.
pub(crate) const MAX_FRAME: u32 = 64 << 20;

#[derive(Debug)]
pub(crate) struct Guard {
    s: Box<dyn ReadWrite>,
    head: [u8; 4],
    have: usize,
    left: usize,
    /// lockdown turned the connection into TLS, or house_arrest into files: no frames to see here any more.
    tls: bool,
}

impl Guard {
    pub fn new(s: Box<dyn ReadWrite>) -> Guard {
        Guard { s, head: [0; 4], have: 0, left: 0, tls: false }
    }
}

impl AsyncRead for Guard {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let me = &mut *self;
        if me.tls || buf.remaining() == 0 {
            return Pin::new(&mut me.s).poll_read(cx, buf);
        }
        // never past the end of the header or of the body, so each is seen whole
        let most = if me.left > 0 { me.left } else { 4 - me.have };
        let mut part = buf.take(most);
        ready!(Pin::new(&mut me.s).poll_read(cx, &mut part))?;
        let got = part.filled();
        let n = got.len();
        if me.left > 0 {
            me.left -= n;
        } else {
            me.head[me.have..me.have + n].copy_from_slice(got);
            me.have += n;
            if me.have == 4 {
                me.have = 0;
                let len = u32::from_be_bytes(me.head);
                if len > MAX_FRAME {
                    return Poll::Ready(Err(io::Error::new(io::ErrorKind::InvalidData, "frame too long")));
                }
                me.left = len as usize;
            }
        }
        // SAFETY: `part` is the start of `buf`'s unfilled space, and its first `n` bytes were filled just now.
        unsafe { buf.assume_init(n) };
        buf.advance(n);
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Guard {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        // our own frames start with the high byte of a small length; 0x16 opens a TLS handshake
        if !self.tls && buf.first() == Some(&0x16) && self.left == 0 && self.have == 0 && buf.get(1) == Some(&3) {
            self.tls = true;
        }
        if self.left == 0 && self.have == 0 && buf.starts_with(b"CFA6LPAA") {
            self.tls = true;
        }
        Pin::new(&mut self.s).poll_write(cx, buf)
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
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn passes_frames_and_stops_absurd_ones() {
        let (a, mut b) = tokio::io::duplex(4096);
        let mut g = Guard::new(Box::new(a));
        b.write_all(b"\0\0\0\x05hello\0\0\0\0\0\0\0\x01x\x7f\0\0\0").await.unwrap();
        let mut all = [0u8; 18];
        g.read_exact(&mut all).await.unwrap();
        assert_eq!(&all, b"\0\0\0\x05hello\0\0\0\0\0\0\0\x01x");
        assert_eq!(g.read(&mut [0; 9]).await.unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    #[tokio::test]
    async fn leaves_tls_alone() {
        let (a, mut b) = tokio::io::duplex(4096);
        let mut g = Guard::new(Box::new(a));
        g.write_all(&[0x16, 3, 1, 0, 9]).await.unwrap();
        b.write_all(&[0xff; 64]).await.unwrap();
        g.read_exact(&mut [0; 64]).await.unwrap();
    }
}
