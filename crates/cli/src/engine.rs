//! The service behind the pipe.

use std::sync::Arc;

use pipe::{Answer, Client, Service, Status};
use proto::wire::Call;
use proto::{Code, Error};

/// The observer; in a side-by-side test copy (`IPHONE_MCP_INSTANCE`) one that never touches a phone.
pub fn start() -> Result<Arc<dyn Service>, String> {
    if winbase::instance::active() {
        return Ok(Arc::new(NoPhones::default()));
    }
    Ok(Arc::new(observer::Observer::new(observer::Windows::start(), observer::Config { jobs: observer::jobs_file(), ..Default::default() })))
}

#[cfg(test)]
pub fn nothing() -> Arc<dyn Service> {
    Arc::new(NoPhones::default())
}

#[derive(Default)]
struct NoPhones {
    paused: std::sync::atomic::AtomicBool,
}

impl Service for NoPhones {
    fn call(&self, _: &Client, call: Call, _: &dyn Fn(f64, f64, String), _: &dyn Fn() -> bool) -> proto::Result<Answer> {
        match call {
            _ if self.status().paused => Err(Error::new(Code::ControlPaused, "paused")),
            Call::Phones(_) => Answer::json(&[(); 0]),
            _ => Err(Error::new(Code::NoPhone, "this is a test copy of iphone-mcp: it never uses a phone")),
        }
    }
    fn client_gone(&self, _: &Client) {}
    fn retire(&self) {}
    fn paused(&self, on: bool) {
        self.paused.store(on, std::sync::atomic::Ordering::Relaxed);
    }
    fn status(&self) -> Status {
        Status { paused: self.paused.load(std::sync::atomic::Ordering::Relaxed), ..Status::default() }
    }
}
