//! What the observer implements and the pipe server calls.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use proto::approve::{Place, Question, Settled};
use proto::wire::{Asks, Call, Image};
use proto::{Activity, PhoneInfo};

/// One connected shim. `id` is never reused within an observer.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Client {
    pub id: u64,
    /// The MCP client's own name, such as `claude-code`.
    pub name: String,
    pub pid: u32,
}

/// `body` is the tool's structured result; images leave through shared memory.
#[derive(Clone, Debug, Default)]
pub struct Answer {
    pub body: serde_json::Value,
    pub images: Vec<Image<Arc<[u8]>>>,
}

impl Answer {
    /// Body only, no image.
    pub fn json(body: &impl serde::Serialize) -> proto::Result<Answer> {
        let body = serde_json::to_value(body).map_err(|e| proto::Error::new(proto::Code::Internal, format!("cannot encode the result: {e}")))?;
        Ok(Answer { body, images: Vec::new() })
    }
}

/// What the idle timer looks at. Must be cheap: read about once a second.
#[derive(Clone, Debug, Default)]
pub struct Status {
    pub phones: Vec<PhoneInfo>,
    pub paused: bool,
    /// Work that must outlive its client, such as a recording: no idle exit meanwhile.
    pub busy: bool,
}

/// What becomes of the questions that wait for the user.
#[derive(Clone, Debug, PartialEq)]
pub enum News {
    /// For the program whose call it is about.
    Ask(Question),
    /// All that are open now, oldest first.
    Open(Vec<Question>),
    Settled { id: u64, how: Settled, by: Option<Place> },
}

/// Somebody who shows the questions to the user. It counts as watching until it is dropped.
pub struct Watch {
    news: Receiver<News>,
    _until: Box<dyn Send>,
}

impl Watch {
    /// `until` is dropped with it.
    pub fn new(news: Receiver<News>, until: impl Send + 'static) -> Watch {
        Watch { news, _until: Box::new(until) }
    }

    pub fn next(&self, most: Duration) -> Result<News, RecvTimeoutError> {
        self.news.recv_timeout(most)
    }
}

pub trait Service: Send + Sync {
    /// Runs one tool call on its own thread; calls from one or many clients may overlap.
    /// `progress(done, total, note)`. Poll `cancelled` between actions: it also turns true when
    /// the client is gone.
    fn call(&self, client: &Client, call: Call, progress: &dyn Fn(f64, f64, String), cancelled: &dyn Fn() -> bool) -> proto::Result<Answer>;
    /// The same for a program that may be able to ask its user. `show` passes on `Ask` and `Settled` of this call's questions.
    fn call_asking(&self, client: &Client, call: Call, _asks: Asks, _show: &dyn Fn(News), progress: &dyn Fn(f64, f64, String), cancelled: &dyn Fn() -> bool) -> proto::Result<Answer> {
        self.call(client, call, progress, cancelled)
    }
    /// The questions that wait for the user now, and what becomes of them. None: this service asks nothing.
    fn watch(&self) -> Option<Watch> {
        None
    }
    /// What the user chose. Err: why it changed nothing.
    fn answer(&self, _from: &Client, _id: u64, _yes: bool, _place: Place) -> Result<Settled, String> {
        Err("There is no such question".into())
    }
    /// This program was told to show the question and can't.
    fn not_shown(&self, _from: &Client, _id: u64) {}
    /// Release its lease and any input it holds. Its running calls see `cancelled`.
    fn client_gone(&self, client: &Client);
    /// Last call before the process exits: finish or cancel the batch, release input, stop
    /// capture, give the phone back to Apple's driver. May be called twice.
    fn retire(&self);
    /// The process was told to stop: from now on nothing more is sent to a phone, and all input is released. Running calls
    /// see `cancelled` too, and say how far they got. `retire` follows.
    fn stopping(&self) {}
    /// `stop --finish`: the step that runs may end, but nothing is repeated or waited for in it, and no other one begins.
    fn finishing(&self) {}
    /// `iphone-mcp pause` and `resume`: takes effect at once and releases all input.
    fn paused(&self, on: bool);
    /// `iphone-mcp pause "<phone>"`: these phones alone, by id or name, and no others any more.
    fn paused_phones(&self, _phones: Vec<String>) {}
    /// That pause came because the user took the phone in their own hands, and is no word about the agents.
    fn paused_for_user(&self) {}
    fn status(&self) -> Status;
    /// The last few lines of the activity log, then each new one. None: there is no log.
    fn watch_activity(&self) -> Option<Receiver<Activity>> {
        None
    }
}
