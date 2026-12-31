//! Property lists on a socket, each after its length: for questions that `idevice` has no function for.

use plist::Dictionary;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::error::*;

type Res<T> = Result<T, Fail>;

/// A list of all processes is about 40 KB.
const MOST: u32 = 4 << 20;

pub(crate) fn frame(d: &Dictionary) -> Res<Vec<u8>> {
    let mut b = vec![0; 4];
    plist::to_writer_xml(&mut b, d).map_err(|_| garbled())?;
    let n = (b.len() - 4) as u32;
    b[..4].copy_from_slice(&n.to_be_bytes());
    Ok(b)
}

pub(crate) async fn write(s: &mut (impl AsyncWrite + Unpin), b: &[u8]) -> Res<()> {
    s.write_all(b).await?;
    Ok(s.flush().await?)
}

pub(crate) async fn read(s: &mut (impl AsyncRead + Unpin)) -> Res<Vec<u8>> {
    let n = s.read_u32().await?;
    if n > MOST {
        return Err(garbled());
    }
    let mut b = vec![0; n as usize];
    s.read_exact(&mut b).await?;
    Ok(b)
}

pub(crate) async fn read_dict(s: &mut (impl AsyncRead + Unpin)) -> Res<Dictionary> {
    let b = read(s).await?;
    if !winbase::bplist::fits(&b, &winbase::bplist::MESSAGE) {
        return Err(garbled());
    }
    plist::from_bytes(&b).map_err(|_| garbled())
}
