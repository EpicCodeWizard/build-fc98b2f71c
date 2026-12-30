//! A stand-in for the relay, by its protocol, version 1. The test plays the relay's part message by message.
#![allow(dead_code)]

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::protocol::CloseFrame;

pub const OPEN: u8 = 0x01;
pub const BODY: u8 = 0x02;
pub const END: u8 = 0x03;
pub const CANCEL: u8 = 0x04;
pub const CREDIT: u8 = 0x05;
pub const HELLO: u8 = 0x06;
pub const DONE: u8 = 0x07;
pub const HEAD: u8 = 0x11;
pub const FROM_BODY: u8 = 0x12;
pub const FROM_END: u8 = 0x13;
pub const FAIL: u8 = 0x14;
pub const CLIENT_KEY: u8 = 0x21;
pub const GIVE_UP: u8 = 0x23;

const WAIT: Duration = Duration::from_secs(20);

type Refusals = VecDeque<(u16, Option<u32>)>;

pub struct Relay {
    pub address: String,
    links: mpsc::UnboundedReceiver<Conn>,
    /// Status and `Retry-After` for the next tries to link.
    pub refuse: Arc<Mutex<Refusals>>,
}

pub struct Conn {
    pub ws: WebSocketStream<TcpStream>,
    pub headers: Vec<(String, String)>,
}

impl Relay {
    pub async fn start() -> Relay {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", l.local_addr().unwrap());
        let (tx, links) = mpsc::unbounded_channel();
        let refuse: Arc<Mutex<Refusals>> = Arc::default();
        let no = refuse.clone();
        tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await {
                let (tx, no) = (tx.clone(), no.clone());
                tokio::spawn(async move {
                    let mut headers = Vec::new();
                    #[allow(clippy::result_large_err)]
                    let look = |r: &Request, a: Response| {
                        assert_eq!((r.method().as_str(), r.uri().path()), ("GET", "/link"));
                        assert!(!r.headers().contains_key("origin") && !r.headers().contains_key("sec-websocket-extensions"));
                        headers = r.headers().iter().map(|(n, v)| (n.to_string(), v.to_str().unwrap().to_string())).collect();
                        match no.lock().unwrap().pop_front() {
                            None => Ok(a),
                            Some((status, after)) => {
                                let mut e = ErrorResponse::new(None);
                                *e.status_mut() = status.try_into().unwrap();
                                if let Some(s) = after {
                                    e.headers_mut().insert("retry-after", s.into());
                                }
                                Err(e)
                            }
                        }
                    };
                    if let Ok(ws) = tokio_tungstenite::accept_hdr_async(s, look).await {
                        let _ = tx.send(Conn { ws, headers });
                    }
                });
            }
        });
        Relay { address, links, refuse }
    }

    /// The next link, before HELLO.
    pub async fn raw(&mut self) -> Conn {
        tokio::time::timeout(WAIT, self.links.recv()).await.expect("nobody linked").unwrap()
    }

    pub async fn link(&mut self) -> Conn {
        let mut c = self.raw().await;
        c.hello("").await;
        c
    }

    pub async fn nobody(&mut self, wait: Duration) {
        assert!(tokio::time::timeout(wait, self.links.recv()).await.is_err(), "it linked again");
    }
}

impl Conn {
    pub fn header(&self, n: &str) -> &str {
        self.headers.iter().find(|h| h.0 == n).map_or("", |h| &h.1)
    }

    /// `more`: lines instead of the usual ones.
    pub async fn hello(&mut self, more: &str) {
        let usual = ["window: 262144", "piece-max: 65536", "request-max: 1048576", "answer-max: 4194304", "calls: 8", "call-seconds: 245", "ping-seconds: 30"];
        let mut s = String::from("protocol: 1\n");
        for l in usual.iter().filter(|l| !more.contains(l.split(':').next().unwrap())) {
            s += &format!("{l}\n");
        }
        self.send(HELLO, 0, (s + more).as_bytes()).await;
    }

    pub async fn send(&mut self, kind: u8, id: u64, content: &[u8]) {
        let mut m = vec![kind];
        m.extend(id.to_be_bytes());
        m.extend(content);
        self.ws.send(Message::Binary(m.into())).await.unwrap();
    }

    pub async fn open(&mut self, id: u64, key: &str, body: &[u8]) {
        self.send(OPEN, id, format!("authorization: Bearer {key}\ncontent-type: application/json\naccept: application/json, text/event-stream\n").as_bytes()).await;
        for p in body.chunks(65536) {
            self.send(BODY, id, p).await;
        }
        self.send(END, id, b"").await;
    }

    /// None: the PC closed it, or nothing came in time.
    pub async fn try_recv(&mut self, wait: Duration) -> Option<(u8, u64, Vec<u8>)> {
        loop {
            match tokio::time::timeout(wait, self.ws.next()).await.ok()?? {
                Ok(Message::Binary(b)) => return Some((b[0], u64::from_be_bytes(b[1..9].try_into().unwrap()), b[9..].to_vec())),
                Ok(Message::Ping(_) | Message::Pong(_)) => {}
                Ok(m) => {
                    assert!(matches!(m, Message::Close(_)), "{m:?}");
                    return None;
                }
                Err(_) => return None,
            }
        }
    }

    pub async fn recv(&mut self) -> (u8, u64, Vec<u8>) {
        self.try_recv(WAIT).await.expect("no message")
    }

    /// The whole answer to `id`, which has to be the only one. Gives credit as the relay does.
    pub async fn answer(&mut self, id: u64) -> (u16, Vec<u8>) {
        let (k, n, c) = self.recv().await;
        assert_eq!((k, n), (HEAD, id));
        let (status, lines) = (u16::from_be_bytes([c[0], c[1]]), String::from_utf8(c[2..].to_vec()).unwrap());
        let mut body = Vec::new();
        loop {
            let (k, n, c) = self.recv().await;
            assert_eq!(n, id);
            match k {
                FROM_BODY => {
                    assert_eq!(lines, "content-type: application/json\n");
                    assert!(c.len() <= 65536);
                    self.send(CREDIT, id, &(c.len().max(1024) as u32).to_be_bytes()).await;
                    body.extend(c);
                }
                FROM_END => return (status, body),
                k => panic!("type {k:#x}"),
            }
        }
    }

    pub async fn call(&mut self, id: u64, key: &str, body: &[u8]) -> (u16, Vec<u8>) {
        self.open(id, key, body).await;
        self.answer(id).await
    }

    pub async fn close(mut self, code: u16) {
        let _ = self.ws.close(Some(CloseFrame { code: code.into(), reason: "".into() })).await;
        while let Some(Ok(_)) = self.ws.next().await {}
    }
}
