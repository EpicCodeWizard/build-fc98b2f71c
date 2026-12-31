//! The service behind the pipe.

use std::sync::Arc;

use pipe::{Answer, Client, Service, Status};
use proto::wire::Call;
use proto::{Code, Error};

/// What answers the calls, and what the live page looks at.
pub struct Engine {
    pub service: Arc<dyn Service>,
    pub source: Arc<dyn view::Source>,
}

impl Engine {
    fn of<T: Service + view::Source + 'static>(t: T) -> Engine {
        let t = Arc::new(t);
        Engine { service: t.clone(), source: t }
    }
}

/// The observer; in a side-by-side test copy (`IPHONE_MCP_INSTANCE`) one that never touches a phone.
pub fn start() -> Result<Engine, String> {
    if winbase::instance::active() {
        return Ok(Engine::of(NoPhones::default()));
    }
    let cfg = observer::Config { jobs: observer::jobs_file(), whose: observer::whose_file(), activity: view::activity::file(), ..Default::default() };
    Ok(Engine::of(observer::Observer::new(observer::Windows::start(), cfg)))
}

/// Answers every call with why this process does nothing, and ends it after the first, so that the next one tries again.
pub fn refusing(why: String, end: impl Fn() + Send + Sync + 'static) -> Arc<dyn Service> {
    Arc::new(Refusing { why, end: Box::new(end) })
}

struct Refusing {
    why: String,
    end: Box<dyn Fn() + Send + Sync>,
}

impl Service for Refusing {
    fn call(&self, _: &Client, _: Call, _: &dyn Fn(f64, f64, String), _: &dyn Fn() -> bool) -> proto::Result<Answer> {
        (self.end)();
        Err(Error::new(Code::ObserverUnavailable, self.why.clone()))
    }
    fn client_gone(&self, _: &Client) {}
    fn retire(&self) {}
    fn paused(&self, _: bool) {}
    fn status(&self) -> Status {
        Status::default()
    }
}

#[cfg(test)]
pub fn nothing() -> Arc<dyn Service> {
    Arc::new(NoPhones::default())
}

struct NoPhones {
    paused: std::sync::atomic::AtomicBool,
    log: Arc<view::Log>,
}

impl Default for NoPhones {
    fn default() -> Self {
        NoPhones { paused: Default::default(), log: view::Log::open(None) }
    }
}

impl view::Source for NoPhones {
    fn look(&self, _: u64, _: std::time::Duration) -> view::Look {
        let state = if self.status().paused { view::State::Paused } else { view::State::Ready };
        view::Look { state, hidden: Some(view::Hidden::Off), ..Default::default() }
    }
    fn activity(&self) -> Arc<view::Log> {
        self.log.clone()
    }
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
