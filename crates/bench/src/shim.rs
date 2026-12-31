//! The real exe over stdio, as a test copy (`IPHONE_MCP_INSTANCE`), so its background process never
//! uses a phone and never meets the user's own.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const MOST: Duration = Duration::from_secs(20);

/// This exe when it is the product, or the one beside it.
pub fn find() -> Option<PathBuf> {
    let p = std::env::current_exe().ok()?.with_file_name("iphone-mcp.exe");
    p.exists().then_some(p)
}

struct Shim {
    child: Child,
    to: ChildStdin,
    from: Receiver<Value>,
}

impl Drop for Shim {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Shim {
    fn start(exe: &Path) -> Result<Shim, String> {
        let mut child = Command::new(exe)
            .env("IPHONE_MCP_INSTANCE", pipe::win::random_token())
            // its observer leaves by itself after about a second
            .env("IPHONE_MCP_IDLE_MINUTES", "0.02")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("{}: {e}", exe.display()))?;
        let (Some(to), Some(out)) = (child.stdin.take(), child.stdout.take()) else { return Err("no pipes to the exe".into()) };
        let (tx, from) = channel();
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                if tx.send(serde_json::from_str(&l).unwrap_or_default()).is_err() {
                    break;
                }
            }
        });
        Ok(Shim { child, to, from })
    }

    fn write(&mut self, v: Value) -> Result<(), String> {
        writeln!(self.to, "{v}").and_then(|()| self.to.flush()).map_err(|e| format!("the exe closed its input: {e}"))
    }

    fn ask(&mut self, id: u64, method: &str, params: Value) -> Result<Value, String> {
        self.write(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))?;
        let end = Instant::now() + MOST;
        loop {
            let v = self.from.recv_timeout(end.saturating_duration_since(Instant::now())).map_err(|_| format!("no answer to {method}"))?;
            if v["id"] == id {
                return if v["result"].is_object() { Ok(v["result"].clone()) } else { Err(format!("{method} failed: {}", v["error"]["message"])) };
            }
        }
    }

    fn hello(&mut self) -> Result<(), String> {
        self.ask(1, "initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "bench", "version": "1" } }))?;
        self.write(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
    }
}

/// Process start to tools listed.
pub fn start_to_tools(exe: &Path) -> Result<f64, String> {
    let t = Instant::now();
    let mut s = Shim::start(exe)?;
    s.hello()?;
    let r = s.ask(2, "tools/list", json!({}))?;
    let ms = t.elapsed().as_secs_f64() * 1e3;
    if r["tools"].as_array().is_none_or(Vec::is_empty) {
        return Err("the exe lists no tools".into());
    }
    Ok(ms)
}

/// The first call, which has to start the background process.
pub fn first_call(exe: &Path) -> Result<f64, String> {
    let mut s = Shim::start(exe)?;
    s.hello()?;
    let t = Instant::now();
    s.ask(2, "tools/call", json!({ "name": "phones", "arguments": {} }))?;
    Ok(t.elapsed().as_secs_f64() * 1e3)
}
