//! The stdio server: lists tools by itself, and passes calls to the observer.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use pipe::client::Patience;
use pipe::{Answer, Connection, Event, Hello, connect_or_start};
use proto::wire::Call;
use proto::{Code, Error};
use rmcp::model::*;
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt};
use tokio::sync::mpsc::unbounded_channel;

use crate::{render, text, tools};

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

struct Shim {
    link: Arc<Link>,
}

/// After a cancel the observer only has to finish one action.
const AFTER_CANCEL: Duration = Duration::from_secs(15);

impl Shim {
    async fn blocking<T: Send + 'static>(&self, f: impl FnOnce(&Link) -> T + Send + 'static) -> proto::Result<T> {
        let link = self.link.clone();
        tokio::task::spawn_blocking(move || f(&link)).await.map_err(|e| Error::new(Code::Internal, e.to_string()))
    }

    async fn forward(&self, call: Call, cx: &RequestContext<RoleServer>) -> proto::Result<Answer> {
        let client = cx.client_info().map_or_else(|| "an MCP client".into(), |i| i.name);
        let token = cx.meta.get_progress_token();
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
            let Ok(id) = conn.start(call.clone(), Box::new(move |e| drop(tx.send(e)))) else {
                if tries > 0 {
                    continue;
                }
                return Err(Error::new(Code::ObserverUnavailable, "the background process keeps closing the connection"));
            };
            let mut cancelled = false;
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
            .with_instructions(text::INSTRUCTIONS)
    }

    async fn list_tools(&self, _: Option<PaginatedRequestParams>, _: RequestContext<RoleServer>) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(tools::SET.tools.clone()))
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        tools::find(name).cloned()
    }

    async fn call_tool(&self, r: CallToolRequestParams, cx: RequestContext<RoleServer>) -> Result<CallToolResponse, ErrorData> {
        let Some(call) = tools::call(&r.name, r.arguments) else {
            return Err(ErrorData::invalid_params(format!("there is no tool `{}`", r.name), None));
        };
        let result = match call {
            Ok(c) => self.forward(c, &cx).await,
            Err(e) => Err(e),
        };
        Ok(render::result(&r.name, result).into())
    }
}

/// Serves MCP on stdin and stdout until the client closes them.
pub fn run(link: Link) -> Result<(), String> {
    // ready by the time the client asks for the list
    std::thread::spawn(|| tools::SET.tools.len());
    let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().map_err(|e| e.to_string())?;
    rt.block_on(async {
        let shim = Shim { link: Arc::new(link) };
        let running = shim.serve(rmcp::transport::stdio()).await.map_err(|e| e.to_string())?;
        running.waiting().await.map(|_| ()).map_err(|e| e.to_string())
    })
}
