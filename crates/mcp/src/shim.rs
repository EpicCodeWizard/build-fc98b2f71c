//! The stdio server: lists tools by itself, and passes calls to the observer.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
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
use crate::alias::Aliases;
use crate::render::Shape;
use crate::tools::Asked;
use crate::{remote, render, text, tools};

/// The way to the observer: found or started on the first call, and again when it went away.
pub struct Link {
    pub pipe: String,
    pub build: u64,
    /// Starts an observer and returns at once.
    pub start: Box<dyn Fn() -> proto::Result<()> + Send + Sync>,
    /// One for each caller: the observer knows a connection by the name it was opened with, and shows that to the user.
    conns: Mutex<HashMap<String, Arc<Connection>>>,
}

/// Whoever calls under yet another name than so many before shares one connection with the others who do.
const CALLERS: usize = 8;

impl Link {
    pub fn new(pipe: String, build: u64, start: impl Fn() -> proto::Result<()> + Send + Sync + 'static) -> Link {
        Link { pipe, build, start: Box::new(start), conns: Mutex::default() }
    }

    fn open(&self, who: &str) -> Option<Arc<Connection>> {
        self.conns.try_lock().ok()?.get(who).filter(|c| c.is_open()).cloned()
    }

    /// Blocks. Calls that arrive together wait for the same connection.
    fn connect(&self, who: &str) -> proto::Result<Arc<Connection>> {
        let mut g = self.conns.lock().unwrap_or_else(|e| e.into_inner());
        g.retain(|_, c| c.is_open());
        let who = if g.len() < CALLERS || g.contains_key(who) { who } else { remote::OTHERS };
        if let Some(c) = g.get(who) {
            return Ok(c.clone());
        }
        let hello = Hello { client: who.into(), build: self.build };
        let c = Arc::new(connect_or_start(&self.pipe, &hello, Patience::default(), &*self.start)?);
        g.insert(who.into(), c.clone());
        Ok(c)
    }

    /// Lets go of a connection to an observer that is on its way out, and waits for its end.
    fn leave(&self, c: &Arc<Connection>) {
        c.wait_exit(Patience::default().retire);
        self.conns.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, x| !Arc::ptr_eq(x, c));
    }
}

#[derive(Clone)]
pub(crate) struct Shim {
    link: Arc<Link>,
    /// Calls come through the relay: less is allowed, and each is reported.
    remote: Option<remote::Heard>,
    /// What the phones are called there.
    aliases: Arc<Aliases>,
    rounds: Arc<Rounds>,
    /// The name of the only client here, from its first call on: some leave it out later, and are the same all the same.
    name: Arc<OnceLock<String>>,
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
        Shim { link, remote: Some(heard), aliases: Arc::default(), rounds: Arc::default(), name: Arc::default() }
    }

    /// Who is calling, as the user will read it.
    fn who(&self, cx: &RequestContext<RoleServer>) -> String {
        match self.remote {
            // what every call says of itself: there is no handshake, and the default would be a name that nobody gave
            Some(_) => remote::caller(cx.meta.client_info().map(|i| i.name).as_deref()),
            None => self.name.get_or_init(|| client(cx)).clone(),
        }
    }

    async fn blocking<T: Send + 'static>(&self, f: impl FnOnce(&Link) -> T + Send + 'static) -> proto::Result<T> {
        let link = self.link.clone();
        tokio::task::spawn_blocking(move || f(&link)).await.map_err(|e| Error::new(Code::Internal, e.to_string()))
    }

    /// `open` gets the question that a client on the newer protocol has to ask first.
    async fn forward(&self, call: Call, asks: Asks, open: &mut Open, cx: &RequestContext<RoleServer>) -> proto::Result<Answer> {
        let who = self.who(cx);
        // progress would make a stream of the answer, which the relay doesn't carry
        let token = cx.meta.get_progress_token().filter(|_| self.remote.is_none());
        let mut tries = 2;
        loop {
            tries -= 1;
            let conn = match self.link.open(&who) {
                Some(c) => c,
                None => {
                    let who = who.clone();
                    self.blocking(move |l| l.connect(&who)).await??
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
            self.aliases.resolve(&mut call);
        }
        let shape = Shape::of(&call, limit);
        if let Err(e) = tools::fit(&mut call, tools::budget(&self.who(&cx))) {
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
        let mut out = render::shaped(shape, result);
        if self.remote.is_some() {
            self.aliases.hide_in(&mut out, matches!(call, Call::Phones(_) | Call::Setup(_) | Call::Diagnose { .. }));
        }
        Ok(out.into())
    }
}

/// Serves MCP on stdin and stdout until the client closes them.
pub fn run(link: Link) -> Result<(), String> {
    // ready by the time the client asks for the list
    std::thread::spawn(|| tools::SET.tools.len());
    let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().map_err(|e| e.to_string())?;
    rt.block_on(async {
        let shim = Shim { link: Arc::new(link), remote: None, aliases: Arc::default(), rounds: Arc::default(), name: Arc::default() };
        let running = shim.serve(rmcp::transport::stdio()).await.map_err(|e| e.to_string())?;
        running.waiting().await.map(|_| ()).map_err(|e| e.to_string())
    })
}
