//! `cargo run --release -p pipe --example latency`: round trips over the real pipe, both ends in
//! this process.

use std::sync::Arc;
use std::time::Instant;

use pipe::{Answer, Client, Connection, Hello, Server, Service, Status};
use proto::wire::{Call, Image};

struct Fake(Arc<[u8]>);

impl Service for Fake {
    fn call(&self, _: &Client, call: Call, _: &dyn Fn(f64, f64, String), _: &dyn Fn() -> bool) -> proto::Result<Answer> {
        let images = match call {
            Call::Screen(_) => vec![Image { mime: "image/jpeg".into(), width: 1, height: 1, data: self.0.clone() }],
            _ => Vec::new(),
        };
        Ok(Answer { body: serde_json::Value::Null, images })
    }
    fn client_gone(&self, _: &Client) {}
    fn retire(&self) {}
    fn paused(&self, _: bool) {}
    fn status(&self) -> Status {
        Status::default()
    }
}

fn main() {
    let name = format!(r"\\.\pipe\iphone-mcp.bench.{}", pipe::win::random_token());
    let s = Server::open(&name, 1, || ()).unwrap();
    s.set_service(Arc::new(Fake(vec![7u8; 200 << 10].into())));
    let t = Instant::now();
    let c = Connection::open(&name, &Hello { client: "bench".into(), build: 1 }).unwrap();
    println!("connect and handshake: {:?}", t.elapsed());
    for (what, call) in [("empty call", Call::Diagnose { phone: None }), ("200 KB image", Call::Screen(Default::default()))] {
        // spaced calls are what an agent makes; back to back is the ceiling
        for gap in [0u64, 5] {
            let n = if gap == 0 { 20_000 } else { 400 };
            let mut us: Vec<f64> = (0..n)
                .map(|_| {
                    std::thread::sleep(std::time::Duration::from_millis(gap));
                    let t = Instant::now();
                    c.call(call.clone()).unwrap();
                    t.elapsed().as_secs_f64() * 1e6
                })
                .collect();
            us.sort_by(f64::total_cmp);
            println!("{what}, {gap} ms apart: p50 {:.0} us, p95 {:.0} us, max {:.0} us", us[n / 2], us[n * 95 / 100], us[n - 1]);
        }
    }
}
