//! Drives the real exe over stdio. The observer is a fake in this process, or the exe's own
//! `observe` as a test copy (`IPHONE_MCP_INSTANCE`), which never uses a phone.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pipe::{Answer, Client, Connection, Hello, Server, Service, Status};
use proto::wire::{Call, Image};
use proto::*;
use serde_json::{Value, json};

struct Fake {
    clients: Mutex<Vec<String>>,
    cancelled: AtomicUsize,
}

impl Service for Fake {
    fn call(&self, c: &Client, call: Call, progress: &dyn Fn(f64, f64, String), cancelled: &dyn Fn() -> bool) -> proto::Result<Answer> {
        self.clients.lock().unwrap().push(c.name.clone());
        match call {
            Call::Phones(_) => Answer::json(&vec![PhoneInfo {
                id: "u1".into(),
                name: "Test".into(),
                model: "iPhone".into(),
                ios: "26".into(),
                state: PhoneState::Ready,
                locked: None,
                notifications: Tri::On,
                usb_mode: Some(UsbMode::Control),
                controlled_by: None,
                next_step: None,
            }]),
            Call::Batch(b) if b.actions[0].what == Do::Home => {
                let r = BatchResult { ok: true, completed: 1, ms: 12.0, view: Some(View { frame_id: 7, width: 10, height: 20, ..View::default() }), ..BatchResult::default() };
                let mut a = Answer::json(&r)?;
                a.images.push(Image { mime: "image/jpeg".into(), width: 10, height: 20, data: vec![0xffu8; 200_000].into() });
                Ok(a)
            }
            Call::Batch(_) => {
                for i in 0..1000 {
                    if cancelled() {
                        self.cancelled.fetch_add(1, SeqCst);
                        return Err(Error::new(Code::Cancelled, "cancelled"));
                    }
                    progress((i + 1) as f64, 1000.0, format!("step {i}"));
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(Error::new(Code::Internal, "never cancelled"))
            }
            Call::Apps { cmd: AppsCmd::Uninstall { .. }, .. } => Err(Error::new(Code::NotPermitted, "Uninstalling needs `confirm: true`.")),
            _ => Answer::json(&()),
        }
    }
    fn client_gone(&self, _: &Client) {}
    fn retire(&self) {}
    fn paused(&self, _: bool) {}
    fn status(&self) -> Status {
        Status::default()
    }
}

fn copy() -> String {
    pipe::win::random_token()
}

fn pipe_of(copy: &str) -> String {
    format!("{}.{copy}", pipe::observer_pipe().unwrap())
}

fn fake(copy: &str) -> (Server, Arc<Fake>) {
    let s = Server::open(&pipe_of(copy), u64::MAX, || ()).unwrap();
    let f = Arc::new(Fake { clients: Mutex::default(), cancelled: AtomicUsize::new(0) });
    s.set_service(f.clone());
    (s, f)
}

struct Shim {
    child: Child,
    to: ChildStdin,
    from: Receiver<Value>,
    next: u64,
    /// The per-request metadata of protocols without a handshake.
    meta: Option<Value>,
}

impl Shim {
    fn start(copy: &str) -> Shim {
        let mut child = Command::new(env!("CARGO_BIN_EXE_iphone-mcp"))
            .env("IPHONE_MCP_INSTANCE", copy)
            .env("IPHONE_MCP_IDLE_MINUTES", "0.02")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, from) = channel();
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(|l| l.ok()) {
                // anything but JSON on stdout breaks the protocol
                let _ = tx.send(serde_json::from_str(&l).unwrap_or_else(|_| panic!("not JSON: {l}")));
            }
        });
        Shim { to: child.stdin.take().unwrap(), child, from, next: 0, meta: None }
    }

    fn write(&mut self, v: Value) {
        writeln!(self.to, "{v}").unwrap();
        self.to.flush().unwrap();
    }

    fn send(&mut self, method: &str, mut params: Value) -> u64 {
        self.next += 1;
        if let Some(m) = &self.meta {
            params["_meta"] = m.clone();
        }
        let v = json!({ "jsonrpc": "2.0", "id": self.next, "method": method, "params": params });
        self.write(v);
        self.next
    }

    fn read(&self) -> Value {
        self.from.recv_timeout(Duration::from_secs(20)).expect("an answer")
    }

    fn ask(&mut self, method: &str, params: Value) -> Value {
        let id = self.send(method, params);
        loop {
            let v = self.read();
            if v["id"] == id {
                assert!(v.get("error").is_none(), "{v}");
                return v["result"].clone();
            }
        }
    }

    fn tool(&mut self, name: &str, args: Value) -> Value {
        self.ask("tools/call", json!({ "name": name, "arguments": args }))
    }

    fn initialize(&mut self, version: &str) -> Value {
        let r = self.ask("initialize", json!({ "protocolVersion": version, "capabilities": {}, "clientInfo": { "name": "test-client", "version": "1" } }));
        self.write(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
        r
    }
}

impl Drop for Shim {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The same checks whatever the protocol version.
fn use_it(s: &mut Shim, f: &Fake) {
    let tools = s.ask("tools/list", json!({}))["tools"].clone();
    let tools = tools.as_array().unwrap();
    assert_eq!(tools.len(), 12);
    assert!(tools.iter().all(|t| t["inputSchema"]["type"] == "object" && t["annotations"]["readOnlyHint"].is_boolean()));

    let r = s.tool("phones", json!({}));
    let t = r["content"][0]["text"].as_str().unwrap();
    assert!(t.contains("(id u1)") && t.contains("ready"), "{r}");
    assert!(r.get("structuredContent").is_none() && tools.iter().all(|t| t.get("outputSchema").is_none()), "some clients would show only that: {r}");

    let r = s.tool("batch", json!({ "actions": [{ "do": "home" }] }));
    assert_eq!(r["content"][1]["type"], "image");
    assert_eq!(r["content"][1]["mimeType"], "image/jpeg");
    assert_eq!(r["content"][1]["data"].as_str().unwrap().len(), 200_000usize.div_ceil(3) * 4);
    assert!(r["content"][0]["text"].as_str().unwrap().contains("frame_id 7"));

    let r = s.tool("apps", json!({ "action": "uninstall", "bundle_id": "x" }));
    assert_eq!(r["isError"], true);
    assert!(r["content"][0]["text"].as_str().unwrap().starts_with("not_permitted:"));

    let r = s.tool("act", json!({ "do": "tap", "label": "x" }));
    assert!(r["content"][0]["text"].as_str().unwrap().contains("has no `label`"));

    assert!(f.clients.lock().unwrap().iter().all(|c| c == "test-client"), "{:?}", f.clients);
}

#[test]
fn every_version_with_a_handshake() {
    for v in ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"] {
        let c = copy();
        let (_s, f) = fake(&c);
        let mut s = Shim::start(&c);
        let r = s.initialize(v);
        assert_eq!(r["protocolVersion"], v);
        assert_eq!(r["serverInfo"]["name"], "iphone-mcp");
        assert!(r["instructions"].as_str().unwrap().starts_with("Control the user's iPhone."));
        use_it(&mut s, &f);
    }
}

#[test]
fn an_unknown_version_gets_one_we_speak() {
    let mut s = Shim::start(&copy());
    let v = s.initialize("2031-01-01")["protocolVersion"].clone();
    assert_eq!(v, "2025-11-25");
}

#[test]
fn the_version_without_a_handshake() {
    let c = copy();
    let (_s, f) = fake(&c);
    let mut s = Shim::start(&c);
    s.meta = Some(json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": { "name": "test-client", "version": "1" },
        "io.modelcontextprotocol/clientCapabilities": {}
    }));
    let r = s.ask("server/discover", json!({}));
    assert!(r["supportedVersions"].as_array().unwrap().iter().any(|v| v == "2026-07-28"), "{r}");
    assert!(r["instructions"].is_string());
    use_it(&mut s, &f);
}

#[test]
fn progress_reaches_the_client_and_cancel_the_observer() {
    let c = copy();
    let (_s, f) = fake(&c);
    let mut s = Shim::start(&c);
    s.initialize("2025-06-18");
    let id = s.send("tools/call", json!({ "name": "act", "arguments": { "do": "spotlight" }, "_meta": { "progressToken": "t" } }));
    for want in 1..=3 {
        let v = s.read();
        assert_eq!(v["method"], "notifications/progress");
        assert_eq!((&v["params"]["progressToken"], v["params"]["progress"].as_f64()), (&json!("t"), Some(want as f64)));
        assert_eq!(v["params"]["total"].as_f64(), Some(1000.0));
    }
    s.write(json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": id } }));
    let end = Instant::now() + Duration::from_secs(5);
    while f.cancelled.load(SeqCst) == 0 {
        assert!(Instant::now() < end, "the cancel never arrived");
        std::thread::sleep(Duration::from_millis(5));
    }
    s.tool("phones", json!({}));
}

#[test]
fn a_dead_client_cancels_its_batch() {
    let c = copy();
    let (_s, f) = fake(&c);
    let mut s = Shim::start(&c);
    s.initialize("2025-06-18");
    s.send("tools/call", json!({ "name": "act", "arguments": { "do": "spotlight" } }));
    while f.clients.lock().unwrap().is_empty() {
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(s);
    let end = Instant::now() + Duration::from_secs(5);
    while f.cancelled.load(SeqCst) == 0 {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn listing_starts_nothing_and_closing_stdin_ends_it() {
    let c = copy();
    let mut s = Shim::start(&c);
    s.initialize("2025-06-18");
    s.ask("tools/list", json!({}));
    let hello = Hello { client: "test".into(), build: 0 };
    assert!(Connection::open(&pipe_of(&c), &hello).is_err(), "an observer runs");
    let Shim { ref mut child, .. } = s;
    let _ = child;
    // replacing stdin closes the old one
    let mut other = Command::new("cmd").args(["/c", "exit"]).stdin(Stdio::piped()).spawn().unwrap();
    s.to = other.stdin.take().unwrap();
    let _ = other.wait();
    let end = Instant::now() + Duration::from_secs(5);
    while s.child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < end, "still running");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The exe may run elevated from Downloads, where anybody can have left a DLL. Every name it
/// imports, before `main` or later, is planted beside it as a file Windows can't load: using one
/// would stop the exe.
#[test]
fn dlls_beside_the_exe_are_not_loaded() {
    let dir = std::env::temp_dir().join(format!("iphone-mcp-plant-{}", copy()));
    std::fs::create_dir(&dir).unwrap();
    let exe = dir.join("iphone-mcp.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_iphone-mcp"), &exe).unwrap();
    let bytes = std::fs::read(&exe).unwrap();
    // each import's name stands in the exe as plain text; api sets and KnownDLLs can't be planted
    let mut names = std::collections::BTreeSet::new();
    for end in bytes.windows(5).enumerate().filter(|(_, w)| w.eq_ignore_ascii_case(b".dll\0")).map(|(i, _)| i) {
        let start = bytes[..end].iter().rposition(|b| !(b.is_ascii_alphanumeric() || b"-_.".contains(b))).map_or(0, |i| i + 1);
        let name = String::from_utf8_lossy(&bytes[start..end]).to_lowercase();
        if !name.is_empty() && name.len() < 60 && !name.starts_with("api-ms") {
            names.insert(name);
        }
    }
    assert!(names.contains("newdev") && names.contains("wintrust"), "{names:?}");
    for n in &names {
        std::fs::write(dir.join(format!("{n}.dll")), b"not a library").unwrap();
    }
    // `doctor` uses the delay-loaded ones too: PnP, signatures, certificates, the TCP table
    for verb in ["version", "doctor"] {
        let o = Command::new(&exe).arg(verb).env("IPHONE_MCP_INSTANCE", copy()).output().unwrap();
        assert!(matches!(o.status.code(), Some(0 | 1)), "{verb}: {:?}", o.status);
        assert!(!o.stdout.is_empty());
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The linker flag that keeps static imports out of the exe's folder, read from the built exe.
#[test]
fn the_exe_carries_the_system32_only_flag() {
    let b = std::fs::read(env!("CARGO_BIN_EXE_iphone-mcp")).unwrap();
    let u16_at = |o: usize| u16::from_le_bytes(b[o..o + 2].try_into().unwrap()) as usize;
    let u32_at = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap()) as usize;
    let pe = u32_at(0x3c);
    assert_eq!(&b[pe..pe + 4], b"PE\0\0");
    let optional = pe + 24;
    assert_eq!(u16_at(optional), 0x20b, "64-bit");
    // data directory 10 is the load configuration
    let rva = u32_at(optional + 112 + 10 * 8);
    let sections = optional + u16_at(pe + 20);
    let at = (0..u16_at(pe + 6))
        .map(|i| sections + i * 40)
        .find(|s| (u32_at(s + 12)..u32_at(s + 12) + u32_at(s + 8)).contains(&rva))
        .map(|s| rva - u32_at(s + 12) + u32_at(s + 20))
        .unwrap();
    assert!(u32_at(at) >= 80);
    assert_eq!(u16_at(at + 78), 0x800, "DependentLoadFlags");
}

/// Real `observe` processes, as a test copy: no phone.
#[test]
fn racing_shims_leave_one_observer_that_exits_when_idle() {
    let c = copy();
    let mut shims: Vec<Shim> = (0..4).map(|_| Shim::start(&c)).collect();
    for s in &mut shims {
        s.initialize("2025-06-18");
    }
    let ids: Vec<u64> = shims.iter_mut().map(|s| s.send("tools/call", json!({ "name": "phones", "arguments": {} }))).collect();
    for (s, id) in shims.iter().zip(ids) {
        let v = s.read();
        assert_eq!(v["id"], id);
        assert!(v["result"]["content"][0]["text"].as_str().unwrap().starts_with("No iPhone is known"), "{v}");
    }
    let hello = Hello { client: "test".into(), build: 0 };
    let o = Connection::open(&pipe_of(&c), &hello).unwrap();
    let pid = o.pid;
    // the losers are gone; the winner answers everyone
    std::thread::sleep(Duration::from_millis(300));
    let mut all = winbase::setup::sys::processes_named("iphone-mcp");
    all.retain(|p| shims.iter().all(|s| s.child.id() != *p));
    assert!(all.contains(&pid));
    // an observer outlives its clients, then leaves by itself
    drop(shims);
    std::thread::sleep(Duration::from_millis(200));
    assert!(o.is_open());
    let p = pipe::win::open_process(pid).unwrap();
    drop(o);
    assert!(pipe::win::wait_exit(&p, Some(Duration::from_secs(20))), "it stays for ever");
}

/// What a test copy's user decided, gone in the end.
struct Decided(pipe::hold::Hold);

impl Decided {
    fn of(copy: &str) -> Decided {
        Decided(pipe::hold::Hold::of(Some(copy)).unwrap())
    }
}

impl Drop for Decided {
    fn drop(&mut self) {
        self.0.turn_on();
        let _ = self.0.pause(false);
    }
}

fn by_hand(copy: &str) {
    let r = Command::new(env!("CARGO_BIN_EXE_iphone-mcp")).env("IPHONE_MCP_INSTANCE", copy).env("IPHONE_MCP_IDLE_MINUTES", "0.02").arg("start").status().unwrap();
    assert!(r.success());
}

fn observer_of(copy: &str, most: Duration) -> Option<Connection> {
    let end = Instant::now() + most;
    loop {
        if let Ok(c) = Connection::open(&pipe_of(copy), &Hello { client: "test".into(), build: 0 }) {
            return Some(c);
        }
        if Instant::now() > end {
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A new MCP server process, and what its first call says.
fn first_call(copy: &str) -> (Shim, String) {
    let mut s = Shim::start(copy);
    s.initialize("2025-06-18");
    let said = s.tool("phones", json!({})).to_string();
    (s, said)
}

fn command(copy: &str, args: &[&str]) -> (Option<i32>, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_iphone-mcp")).env("IPHONE_MCP_INSTANCE", copy).env("IPHONE_MCP_IDLE_MINUTES", "0.02").args(args).stdin(Stdio::null()).output().unwrap();
    (o.status.code(), String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr))
}

/// The commands as the user types them, on a process that runs.
#[test]
fn stop_and_pause_take_effect_at_once_and_only_the_user_lifts_them() {
    let c = copy();
    let d = Decided::of(&c);
    let (mut s, _) = first_call(&c);
    let pid = observer_of(&c, Duration::from_secs(5)).unwrap().pid;
    let (code, said) = command(&c, &["pause"]);
    assert!(code == Some(0) && said.starts_with("Paused.") && said.contains("iphone-mcp resume"), "{said}");
    assert!(s.tool("phones", json!({})).to_string().contains("control_paused"));
    assert_eq!(observer_of(&c, Duration::ZERO).unwrap().pid, pid, "the same process");
    let (code, said) = command(&c, &["resume"]);
    assert!(code == Some(0) && said.starts_with("Resumed."), "{said}");
    assert!(!s.tool("phones", json!({})).to_string().contains("control_paused"));
    for args in [&["stop"][..], &["stop", "--finish"]] {
        let p = pipe::win::open_process(observer_of(&c, Duration::from_secs(5)).unwrap().pid).unwrap();
        let (code, said) = command(&c, args);
        assert!(code == Some(0) && said.starts_with("Stopped.") && said.contains("iphone-mcp start"), "{said}");
        assert!(pipe::win::wait_exit(&p, Some(Duration::from_secs(10))));
        assert!(d.0.is_off());
        assert!(s.tool("phones", json!({})).to_string().contains("turned iphone-mcp off"));
        assert!(observer_of(&c, Duration::from_millis(500)).is_none(), "started all the same");
        let (code, said) = command(&c, &["start"]);
        assert!(code == Some(0) && said.starts_with("Started."), "{said}");
        assert!(!s.tool("phones", json!({})).to_string().contains("turned iphone-mcp off"));
    }
}

/// It hangs, whatever the reason: the user's word holds all the same, and soon.
#[test]
fn a_process_that_hangs_is_ended_by_pause_and_by_stop() {
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtSuspendProcess(process: *mut std::ffi::c_void) -> i32;
    }
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SUSPEND_RESUME};
    for (args, says) in [(&["pause"][..], "starts paused"), (&["stop"], "ended by force"), (&["stop", "--finish"], "ended by force")] {
        let c = copy();
        let d = Decided::of(&c);
        by_hand(&c);
        let pid = observer_of(&c, Duration::from_secs(5)).unwrap().pid;
        let p = pipe::win::open_process(pid).unwrap();
        // SAFETY: the test copy's own process, which nothing else uses; the handle is not kept.
        unsafe { assert_eq!(NtSuspendProcess(OpenProcess(PROCESS_SUSPEND_RESUME, false, pid).unwrap().0), 0) };
        let t = Instant::now();
        let (code, said) = command(&c, args);
        assert!(code == Some(0) && said.contains(says), "{args:?}: {said}");
        assert!(t.elapsed() < Duration::from_secs(20) && pipe::win::wait_exit(&p, Some(Duration::ZERO)), "{args:?}: {:?}", t.elapsed());
        assert_eq!((d.0.is_paused(), d.0.is_off()), (args == ["pause"], args != ["pause"]));
    }
}

/// As an update, `release` or an uninstall ends it: what the user decided stays as it was, on or off.
#[test]
fn whoever_else_ends_it_leaves_no_mark() {
    let c = copy();
    let d = Decided::of(&c);
    let (mut s, _) = first_call(&c);
    let newer = Hello { client: "a newer build".into(), build: u64::MAX };
    assert!(Connection::open(&pipe_of(&c), &newer).unwrap().end(Duration::ZERO, Duration::from_secs(10)));
    assert!(!d.0.is_off());
    assert!(!s.tool("phones", json!({})).to_string().contains("turned iphone-mcp off"), "the next call starts it");
    assert!(command(&c, &["stop"]).0 == Some(0) && d.0.is_off());
    // nothing runs, and the new exe is there: still the user's word
    assert!(first_call(&c).1.contains("turned iphone-mcp off"));
}

/// With nothing running there is nobody else to write it down.
#[test]
fn stop_holds_also_when_nothing_ran() {
    let c = copy();
    let _d = Decided::of(&c);
    let (code, said) = command(&c, &["stop"]);
    assert!(code == Some(0) && said.starts_with("Stopped.") && said.contains("not running"), "{said}");
    let (_s, said) = first_call(&c);
    assert!(said.contains("turned iphone-mcp off"), "{said}");
    // a start that was on its way already gives up by itself
    let r = Command::new(env!("CARGO_BIN_EXE_iphone-mcp")).env("IPHONE_MCP_INSTANCE", &c).arg("observe").status().unwrap();
    assert_eq!(r.code(), Some(0));
    assert!(observer_of(&c, Duration::ZERO).is_none());
}

#[test]
fn when_it_is_off_no_agent_starts_it_and_the_user_does() {
    let c = copy();
    let d = Decided::of(&c);
    d.0.turn_off().unwrap();
    let (mut s, said) = first_call(&c);
    // a client that was started anew asks again, and any other tool is no way round
    let (_t, again) = first_call(&c);
    let setup = s.tool("setup", json!({ "action": "next" })).to_string();
    for said in [said, again, setup, s.tool("phones", json!({})).to_string()] {
        assert!(said.contains("The user turned iphone-mcp off") && said.contains("iphone-mcp start"), "{said}");
    }
    assert!(observer_of(&c, Duration::from_millis(500)).is_none(), "started all the same");
    assert!(d.0.is_off(), "asking lifted it");
    by_hand(&c);
    assert!(observer_of(&c, Duration::from_secs(10)).is_some());
    assert!(!d.0.is_off());
    let said = s.tool("phones", json!({})).to_string();
    assert!(!said.contains("turned iphone-mcp off"), "{said}");
}

#[test]
fn pause_is_still_on_after_a_crash_and_after_a_start_by_hand() {
    let c = copy();
    let d = Decided::of(&c);
    d.0.pause(true).unwrap();
    let (mut s, said) = first_call(&c);
    assert!(said.contains("control_paused"), "{said}");
    // it ends without a chance to write anything down
    let pid = observer_of(&c, Duration::from_secs(5)).unwrap().pid;
    let p = pipe::win::open_process(pid).unwrap();
    assert!(Command::new("taskkill").args(["/F", "/PID", &pid.to_string()]).stdout(Stdio::null()).status().unwrap().success());
    assert!(pipe::win::wait_exit(&p, Some(Duration::from_secs(10))));
    let said = s.tool("phones", json!({})).to_string();
    assert!(said.contains("control_paused"), "{said}");
    assert_ne!(observer_of(&c, Duration::from_secs(5)).unwrap().pid, pid);
    // off again, and the next one starts without it
    d.0.pause(false).unwrap();
    let o = observer_of(&c, Duration::from_secs(5)).unwrap();
    let (pid, p) = (o.pid, pipe::win::open_process(o.pid).unwrap());
    drop(o);
    assert!(Command::new("taskkill").args(["/F", "/PID", &pid.to_string()]).stdout(Stdio::null()).status().unwrap().success());
    assert!(pipe::win::wait_exit(&p, Some(Duration::from_secs(10))));
    let said = s.tool("phones", json!({})).to_string();
    assert!(!said.contains("control_paused"), "{said}");
}

/// The way out of a package works outside of one too, and leaves an observer and nothing else.
#[test]
fn the_step_in_between_starts_an_observer_and_ends() {
    let c = copy();
    let s = Command::new(env!("CARGO_BIN_EXE_iphone-mcp")).env("IPHONE_MCP_INSTANCE", &c).env("IPHONE_MCP_IDLE_MINUTES", "0.02").arg("start-outside").status().unwrap();
    assert_eq!(s.code(), Some(0));
    let hello = Hello { client: "test".into(), build: 0 };
    let end = Instant::now() + Duration::from_secs(10);
    let o = loop {
        match Connection::open(&pipe_of(&c), &hello) {
            Ok(o) => break o,
            Err(_) => assert!(Instant::now() < end, "no observer"),
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let p = pipe::win::open_process(o.pid).unwrap();
    drop(o);
    assert!(pipe::win::wait_exit(&p, Some(Duration::from_secs(20))), "it stays for ever");
}

/// `cargo test --profile spike -p iphone-mcp -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn how_fast() {
    let c = copy();
    let (_s, _f) = fake(&c);
    let (mut list, mut first) = (Vec::new(), Vec::new());
    for _ in 0..40 {
        let t = Instant::now();
        let mut s = Shim::start(&c);
        s.initialize("2025-06-18");
        s.ask("tools/list", json!({}));
        list.push(t.elapsed().as_secs_f64() * 1e3);
        let t = Instant::now();
        s.tool("phones", json!({}));
        first.push(t.elapsed().as_secs_f64() * 1e3);
        if list.len() == 40 {
            for (what, call) in [("call over MCP", json!({ "do": "release" })), ("with a 200 KB image", json!({ "do": "home" }))] {
                if what.starts_with("call") {
                    let v: Vec<f64> = (0..300).map(|_| time(|| drop(s.tool("phones", json!({}))))).collect();
                    report(what, v);
                } else {
                    report(what, (0..300).map(|_| time(|| drop(s.tool("act", call.clone())))).collect());
                }
            }
        }
    }
    report("process start to tools listed", list);
    report("first call, observer running", first);
    let cold: Vec<f64> = (0..5)
        .map(|_| {
            let mut s = Shim::start(&copy());
            s.initialize("2025-06-18");
            time(|| drop(s.tool("phones", json!({}))))
        })
        .collect();
    report("first call, no observer", cold);
}

fn time(f: impl FnOnce()) -> f64 {
    let t = Instant::now();
    f();
    t.elapsed().as_secs_f64() * 1e3
}

fn report(what: &str, mut v: Vec<f64>) {
    v.sort_by(f64::total_cmp);
    println!("{what}: p50 {:.2} ms, p95 {:.2} ms", v[v.len() / 2], v[v.len() * 95 / 100]);
}
