//! The stdio server: lists tools by itself, and passes calls to the observer.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use pipe::client::Patience;
use pipe::{Answer, Connection, Event, Hello, connect_or_start};
use proto::approve::Question;
use proto::wire::{Asks, Call};
use proto::{Code, Error};
use rmcp::model::*;
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt};
use tokio::sync::mpsc::unbounded_channel;

use crate::asking::{self, Rounds, Shown};
use crate::render::Shape;
use crate::tools::Asked;
use crate::{remote, render, text, tools};

/// The way to the observer: found or started on the first call, and again when it went away.
pub struct Link {
    pub pipe: String,
    pub build: u64,
    /// Starts an observer and returns at once.
    pub start: Box<dyn Fn() -> proto::Result<()> + Send + Sync>,
    conn: Mutex<Option<Arc<Connection>>>,
}

impl Link {
    pub fn new(pipe: String, build: u64, start: impl Fn() -> proto::Result<()> + Send + Sync + 'static) -> Link {
        Link { pipe, build, start: Box::new(start), conn: Mutex::new(None) }
    }

    fn open(&self) -> Option<Arc<Connection>> {
        self.conn.try_lock().ok()?.clone().filter(|c| c.is_open())
    }

    /// Blocks. Calls that arrive together wait for the same connection.
    fn connect(&self, client: &str) -> proto::Result<Arc<Connection>> {
        let mut g = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = g.as_ref().filter(|c| c.is_open()) {
            return Ok(c.clone());
        }
        *g = None;
        let hello = Hello { client: client.into(), build: self.build };
        let c = Arc::new(connect_or_start(&self.pipe, &hello, Patience::default(), &*self.start)?);
        *g = Some(c.clone());
        Ok(c)
    }

    /// Lets go of a connection to an observer that is on its way out, and waits for its end.
    fn leave(&self, c: &Arc<Connection>) {
        c.wait_exit(Patience::default().retire);
        let mut g = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        if g.as_ref().is_some_and(|x| Arc::ptr_eq(x, c)) {
            *g = None;
        }
    }
}

#[derive(Clone)]
pub(crate) struct Shim {
    link: Arc<Link>,
    /// Calls come through the relay: less is allowed, and each is reported.
    remote: Option<remote::Heard>,
    rounds: Arc<Rounds>,
}

/// A question that the client is to ask before the call can go on, and the connection it came by.
type Open = Option<(Question, Arc<Connection>)>;

fn client(cx: &RequestContext<RoleServer>) -> String {
    cx.client_info().map_or_else(|| "an MCP client".into(), |i| i.name)
}

/// After a cancel the observer only has to finish one action.
const AFTER_CANCEL: Duration = Duration::from_secs(15);

impl Shim {
    pub(crate) fn remote(link: Arc<Link>, heard: remote::Heard) -> Shim {
        Shim { link, remote: Some(heard), rounds: Arc::default() }
    }

    async fn blocking<T: Send + 'static>(&self, f: impl FnOnce(&Link) -> T + Send + 'static) -> proto::Result<T> {
        let link = self.link.clone();
        tokio::task::spawn_blocking(move || f(&link)).await.map_err(|e| Error::new(Code::Internal, e.to_string()))
    }

    /// `open` gets the question that a client on the newer protocol has to ask first.
    async fn forward(&self, call: Call, asks: Asks, open: &mut Open, cx: &RequestContext<RoleServer>) -> proto::Result<Answer> {
        let client = client(cx);
        let client = if self.remote.is_some() { format!("{client} (remote)") } else { client };
        // progress would make a stream of the answer, which the relay doesn't carry
        let token = cx.meta.get_progress_token().filter(|_| self.remote.is_none());
        let mut tries = 2;
        loop {
            tries -= 1;
            let conn = match self.link.open() {
                Some(c) => c,
                None => {
                    let client = client.clone();
                    self.blocking(move |l| l.connect(&client)).await??
                }
            };
            let (tx, mut rx) = unbounded_channel();
            let Ok(id) = conn.start_asking(call.clone(), asks, Box::new(move |e| drop(tx.send(e)))) else {
                if tries > 0 {
                    continue;
                }
                return Err(Error::new(Code::ObserverUnavailable, "the background process keeps closing the connection"));
            };
            let mut cancelled = false;
            let mut shown = Shown::default();
            let end = loop {
                tokio::select! {
                    e = rx.recv() => match e {
                        Some(Event::Progress { done, total, note }) => {
                            if let Some(t) = token.clone().filter(|_| !cancelled) {
                                let mut p = ProgressNotificationParam::new(t, done);
                                p.total = Some(total);
                                p.message = (!note.is_empty()).then_some(note);
                                let _ = cx.peer.notify_progress(p).await;
                            }
                        }
                        // nobody was told that this one could, so none should come
                        Some(Event::Ask(q)) if self.remote.is_some() => conn.not_shown(q.id),
                        Some(Event::Ask(q)) if asks == Asks::After => *open = Some((q, conn.clone())),
                        Some(Event::Ask(q)) => shown.show(&conn, &cx.peer, q),
                        Some(Event::Settled { id, .. }) => shown.over(id),
                        Some(e) => break e,
                        None => break Event::Lost,
                    },
                    () = cx.ct.cancelled(), if !cancelled => {
                        cancelled = true;
                        conn.cancel(id);
                    }
                    () = tokio::time::sleep(AFTER_CANCEL), if cancelled => {
                        return Err(Error::new(Code::Cancelled, "cancelled"));
                    }
                }
            };
            match end {
                // refused before it ran, by an observer that is leaving
                Event::Done(Err(e)) if e.code == Code::ObserverUnavailable && tries > 0 && !cancelled => {
                    self.blocking(move |l| l.leave(&conn)).await?;
                }
                Event::Done(r) => return r,
                _ if tries > 0 && !cancelled && tools::is_read(&call) => {}
                _ => {
                    let d = "the background process stopped during the call, so part of it may have happened. Look at the phone with `screen` before going on";
                    return Err(Error::new(Code::ObserverUnavailable, d));
                }
            }
        }
    }
}

impl ServerHandler for Shim {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("iphone-mcp", env!("CARGO_PKG_VERSION")).with_title("iPhone"))
            .with_instructions(if self.remote.is_some() { remote::instructions() } else { text::instructions() })
    }

    async fn list_tools(&self, _: Option<PaginatedRequestParams>, _: RequestContext<RoleServer>) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(tools::SET.tools.iter().filter(|t| self.remote.is_none() || remote::offers(&t.name)).cloned().collect()))
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        tools::find(name).cloned()
    }

    async fn call_tool(&self, r: CallToolRequestParams, cx: RequestContext<RoleServer>) -> Result<CallToolResponse, ErrorData> {
        let Some(asked) = tools::ask(&r.name, r.arguments) else {
            return Err(ErrorData::invalid_params(format!("there is no tool `{}`", r.name), None));
        };
        let (mut call, limit) = match asked {
            Ok(Asked::Call { call, limit }) => (*call, limit),
            Ok(Asked::Help(text)) => return Ok(render::plain(text).into()),
            Err(e) => return Ok(render::error(&e).into()),
        };
        if let Some(heard) = &self.remote {
            heard(&r.name);
            if let Err(e) = remote::allow(&mut call) {
                return Ok(render::error(&e).into());
            }
        }
        let shape = Shape::of(&call, limit);
        if let Err(e) = tools::fit(&mut call, tools::budget(&client(&cx))) {
            return Ok(render::shaped(shape, Err(e)).into());
        }
        // whoever calls from afar is asked nothing, whatever they say they can show, and an answer from there counts for nothing: the
        // user's yes is given at the PC. What came back would also take the place of the call that was just checked
        let mut asks = if self.remote.is_some() { Asks::No } else { asking::able(&cx) };
        if self.remote.is_none()
            // it comes back with what the user chose
            && let Some((c, a)) = self.rounds.back(r.request_state.as_deref(), r.input_responses.as_ref())
        {
            (call, asks) = (c, a);
        }
        let mut open = None;
        let result = self.forward(call.clone(), asks, &mut open, &cx).await;
        if let (Some((q, conn)), Some(next)) = (open, asking::goes_on(&call, &result)) {
            return Ok(self.rounds.ask(&q, next, conn).into());
        }
        Ok(render::shaped(shape, result).into())
    }
}

/// Serves MCP on stdin and stdout until the client closes them.
pub fn run(link: Link) -> Result<(), String> {
    // ready by the time the client asks for the list
    std::thread::spawn(|| tools::SET.tools.len());
    let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().map_err(|e| e.to_string())?;
    rt.block_on(async {
        let shim = Shim { link: Arc::new(link), remote: None, rounds: Arc::default() };
        let running = shim.serve(rmcp::transport::stdio()).await.map_err(|e| e.to_string())?;
        running.waiting().await.map(|_| ()).map_err(|e| e.to_string())
    })
}
