//! Remote access with the real exe, against a stand-in for the relay and a fake observer. Each test is a side-by-side copy
//! with files of its own.

#[path = "../../remote/tests/relay/mod.rs"]
mod relay;
#[path = "../../observer/tests/common/mod.rs"]
mod pc;

use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pipe::hold::Hold;
use pipe::{Answer, Client, News, Server, Service, Status};
use proto::approve::{Act, Question};
use proto::wire::{Asks, Call, Image};
use proto::*;
use relay::*;
use remote::keys;
use remote::store::{Settings, Store};
use serde_json::{Value, json};

const EXE: &str = env!("CARGO_BIN_EXE_iphone-mcp");

const UDID: &str = "ABCDEF01-0123456789ABCDEF";

#[derive(Default)]
struct Fake {
    calls: Mutex<Vec<(String, Call)>>,
    cancelled: AtomicUsize,
    gone: AtomicUsize,
    /// What each call said about showing questions.
    asks: Mutex<Vec<Asks>>,
    not_shown: AtomicUsize,
}

impl Service for Fake {
    fn call(&self, c: &Client, call: Call, progress: &dyn Fn(f64, f64, String), cancelled: &dyn Fn() -> bool) -> proto::Result<Answer> {
        self.calls.lock().unwrap().push((c.name.clone(), call.clone()));
        progress(1.0, 2.0, "half".into());
        match call {
            Call::Screen(_) => {
                let mut a = Answer::json(&View { frame_id: 7, width: 10, height: 20, ..View::default() })?;
                a.images.push(Image { mime: "image/jpeg".into(), width: 10, height: 20, data: vec![0xffu8; 700_000].into() });
                Ok(a)
            }
            Call::Batch(_) => {
                for _ in 0..1000 {
                    if cancelled() {
                        self.cancelled.fetch_add(1, SeqCst);
                        return Err(Error::new(Code::Cancelled, "cancelled"));
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(Error::new(Code::Internal, "never cancelled"))
            }
            Call::Device { .. } => Err(Error::new(Code::PhoneLocked, "The phone is locked")),
            Call::Setup(_) => Err(Error::new(Code::NoPhone, "No phone called 'x'").closest(vec![UDID.into()])),
            _ => Answer::json(&Vec::<PhoneInfo>::new()),
        }
    }
    /// It asks before a tap, and shows the question also to somebody who said they can't.
    fn call_asking(&self, c: &Client, call: Call, asks: Asks, show: &dyn Fn(News), progress: &dyn Fn(f64, f64, String), cancelled: &dyn Fn() -> bool) -> proto::Result<Answer> {
        self.asks.lock().unwrap().push(asks);
        if !matches!(&call, Call::Batch(b) if b.resume.is_some() || matches!(b.actions[..], [Action { what: Do::Tap { .. }, .. }])) {
            return self.call(c, call, progress, cancelled);
        }
        self.calls.lock().unwrap().push((c.name.clone(), call));
        show(News::Ask(Question { id: 7, act: Act::Send, what: "Tap 'Send'".into(), to: None, text: None, app: None, phone: "iPhone".into(), reason: None, client: c.name.clone(), asked: 0, until: 60_000 }));
        std::thread::sleep(Duration::from_millis(100));
        let e = Error::new(Code::NeedsApproval, "Nothing was sent: this needs the user's own yes");
        Answer::json(&BatchResult { failed: Some(Failed { index: 0, sent: false, error: e }), resume: Some("r1".into()), ..BatchResult::default() })
    }
    fn answer(&self, _: &Client, id: u64, _: bool, _: proto::approve::Place) -> std::result::Result<proto::approve::Settled, String> {
        panic!("somebody afar answered question {id}");
    }
    fn not_shown(&self, _: &Client, _: u64) {
        self.not_shown.fetch_add(1, SeqCst);
    }
    fn client_gone(&self, _: &Client) {
        self.gone.fetch_add(1, SeqCst);
    }
    fn retire(&self) {}
    fn paused(&self, _: bool) {}
    fn status(&self) -> Status {
        Status::default()
    }
}

struct Pc {
    copy: String,
    store: Store,
    key: String,
    link: Option<Child>,
    observer: Arc<Fake>,
    _server: Server,
}

impl Drop for Pc {
    fn drop(&mut self) {
        if let Some(mut c) = self.link.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        self.store.forget();
        self.hold().turn_on();
    }
}

impl Pc {
    fn new(r: &Relay) -> Pc {
        let fake = Arc::new(Fake::default());
        let mut p = Pc::with(r, fake.clone());
        p.observer = fake;
        p
    }

    fn with(r: &Relay, service: Arc<dyn Service>) -> Pc {
        let copy = pipe::win::random_token();
        let store = Store::new(&winbase::setup::sys::local_app_data().unwrap().join("iphone-mcp"), Some(&copy));
        let key = keys::fresh(keys::CLIENT).unwrap();
        let client = keys::hash(&key);
        store.keep(&Settings { relay: r.address.clone(), name: "secret-name".into(), pc_key: keys::fresh(keys::PC).unwrap(), client, registered: Some(client), waiting: None }).unwrap();
        let server = Server::open(&format!("{}.{copy}", pipe::observer_pipe().unwrap()), u64::MAX, || ()).unwrap();
        server.set_service(service);
        Pc { copy, store, key, link: None, observer: Arc::default(), _server: server }
    }

    /// As `remote on` does once the user has agreed.
    fn on(&mut self) {
        self.store.turn_on().unwrap();
        self.link = Some(Command::new(EXE).env("IPHONE_MCP_INSTANCE", &self.copy).arg("remote-link").stdin(Stdio::null()).stdout(Stdio::null()).spawn().unwrap());
    }

    fn hold(&self) -> Hold {
        Hold::of(Some(&self.copy)).unwrap()
    }

    fn run(&self, args: &[&str]) -> (i32, String) {
        let Output { status, stdout, stderr } = Command::new(EXE).env("IPHONE_MCP_INSTANCE", &self.copy).args(args).stdin(Stdio::null()).output().unwrap();
        (status.code().unwrap(), String::from_utf8_lossy(&[stdout, stderr].concat()).into_owned())
    }

    fn ended(&mut self) {
        let c = self.link.as_mut().unwrap();
        for _ in 0..250 {
            if c.try_wait().unwrap().is_some() {
                self.link = None;
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the background process still runs");
    }
}

async fn ask(c: &mut Conn, id: u64, key: &str, method: &str, params: Value) -> Value {
    let (s, b) = c.call(id, key, json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string().as_bytes()).await;
    let v: Value = serde_json::from_slice(&b).unwrap_or_else(|_| panic!("{s}: {}", String::from_utf8_lossy(&b)));
    assert!(s == 200 && v["id"] == id && v.get("error").is_none(), "{s} {v}");
    v["result"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_on_the_internet_sees_the_phone() {
    let mut r = Relay::start().await;
    let mut p = Pc::new(&r);
    p.on();
    let mut c = r.link().await;
    let i = ask(&mut c, 1, &p.key, "initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "web", "version": "1" } })).await;
    assert!(i["serverInfo"]["name"] == "iphone-mcp" && i["instructions"].as_str().unwrap().starts_with("Control the user's iPhone over the internet"));
    // a notification has no answer
    assert_eq!(c.call(2, &p.key, br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).await, (202, vec![]));
    let l = ask(&mut c, 3, &p.key, "tools/list", json!({})).await;
    let names: Vec<_> = l["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["batch", "screen", "device", "phones", "setup", "help"]);
    // a picture in several pieces, and progress that doesn't get in its way
    let s = ask(&mut c, 4, &p.key, "tools/call", json!({ "name": "screen", "arguments": {}, "_meta": { "progressToken": 1 } })).await;
    assert!(s["content"][1]["data"].as_str().unwrap().len() > 900_000);
    // a locked phone is as closed as here
    let e = ask(&mut c, 5, &p.key, "tools/call", json!({ "name": "device", "arguments": { "action": "battery" } })).await;
    assert!(e["isError"] == true && e["content"][0]["text"].as_str().unwrap().starts_with("phone_locked"));
    let n = p.observer.calls.lock().unwrap().len();
    let e = ask(&mut c, 6, &p.key, "tools/call", json!({ "name": "files", "arguments": { "action": "pull", "path": "/DCIM", "to": "C:/x" } })).await;
    assert!(e["isError"] == true && e["content"][0]["text"].as_str().unwrap().contains("not possible over the internet"));
    assert_eq!(p.observer.calls.lock().unwrap().len(), n, "it never got to the observer");
    assert!(p.observer.calls.lock().unwrap().iter().all(|(who, _)| who.starts_with("from afar: ")));
    assert_eq!(c.call(7, &p.key, b"{ nonsense").await.0, 400);
    let (code, s) = p.run(&["remote", "status"]);
    assert!(code == 0 && s.contains("On, connected") && (s.contains("7 h 59 min") || s.contains("8 h 0 min")) && s.contains("min ago: screen") && s.contains("min ago: files"), "{s}");
    assert!(!s.contains("secret-name") && !s.contains("imk_") && !s.contains("imp_"), "an agent may read this: {s}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn off_cuts_off_what_runs() {
    let mut r = Relay::start().await;
    let mut p = Pc::new(&r);
    let batch = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "act", "arguments": { "do": "home" } } }).to_string();
    let wait = |f: &dyn Fn() -> bool| (0..500).any(|_| f() || { std::thread::sleep(Duration::from_millis(20)); false });
    for (i, stop) in [false, true].into_iter().enumerate() {
        p.on();
        let mut c = r.link().await;
        // the client goes away
        c.open(1, &p.key, batch.as_bytes()).await;
        assert!(wait(&|| p.observer.calls.lock().unwrap().len() == 2 * i + 1));
        c.send(CANCEL, 1, b"").await;
        assert!(wait(&|| p.observer.cancelled.load(SeqCst) == 2 * i + 1));
        // the user ends it
        let gone = p.observer.gone.load(SeqCst);
        c.open(2, &p.key, batch.as_bytes()).await;
        assert!(wait(&|| p.observer.calls.lock().unwrap().len() == 2 * i + 2));
        if stop {
            p.hold().turn_off().unwrap();
        } else {
            let (code, s) = p.run(&["remote", "off"]);
            assert!(code == 0 && s.contains("Remote access is off"), "{s}");
        }
        p.ended();
        assert!(wait(&|| p.observer.cancelled.load(SeqCst) == 2 * i + 2), "a call ran on after the end: {} cancelled, client gone {} times", p.observer.cancelled.load(SeqCst), p.observer.gone.load(SeqCst));
        // told once more when a call outlived its client
        assert!(wait(&|| p.observer.gone.load(SeqCst) > gone), "nobody told the observer that the client left");
        println!("after the end: {} calls, {} cancelled, client gone {} times", p.observer.calls.lock().unwrap().len(), p.observer.cancelled.load(SeqCst), p.observer.gone.load(SeqCst));
        assert!(p.store.on().is_none(), "`start` must not bring it back");
        r.nobody(Duration::from_millis(500)).await;
    }
    assert!(p.run(&["remote", "status"]).1.contains("Off."));
}

/// The user's yes is given at the PC. Whoever calls from afar sees no question, whatever they say they can show, and what they bring back as
/// an answer counts for nothing: neither for the question, nor to slip in a call that was never checked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nobody_afar_can_say_yes() {
    let mut r = Relay::start().await;
    let mut p = Pc::new(&r);
    p.on();
    let mut c = r.link().await;
    let meta = |v: &str| {
        let mut m = json!({ "io.modelcontextprotocol/clientInfo": { "name": "web", "version": "1" }, "io.modelcontextprotocol/clientCapabilities": { "elicitation": { "form": {} } } });
        if v >= "2026" {
            m["io.modelcontextprotocol/protocolVersion"] = json!(v);
        }
        m
    };
    let tap = json!({ "actions": [{ "do": "tap", "text": "Send" }] });
    for (i, v) in ["2026-07-28", "2025-06-18"].into_iter().enumerate() {
        for (j, more) in [json!({}), json!({ "requestState": "0", "inputResponses": { "approval": { "action": "accept", "content": {} } } })].into_iter().enumerate() {
            let id = (10 * i + j + 1) as u64;
            let mut params = json!({ "name": "batch", "arguments": tap, "_meta": meta(v) });
            params.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            c.send(OPEN, id, format!("authorization: Bearer {}\ncontent-type: application/json\naccept: application/json, text/event-stream\nmcp-protocol-version: {v}\nmcp-method: tools/call\nmcp-name: batch\n", p.key).as_bytes()).await;
            c.send(BODY, id, json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": params }).to_string().as_bytes()).await;
            c.send(END, id, b"").await;
            // one whole answer, and no question in it
            let (s, b) = c.answer(id).await;
            let t = String::from_utf8(b).unwrap();
            assert!(s == 200 && t.contains("needs_approval") && !t.contains("input_required") && !t.contains("elicitation"), "{v} {j}: {s} {t}");
        }
    }
    // the way on is another call, which is asked about again
    let a = ask(&mut c, 50, &p.key, "tools/call", json!({ "name": "batch", "arguments": { "resume": "r1" } })).await;
    assert!(a.to_string().contains("needs_approval"), "{a}");
    assert!(p.observer.asks.lock().unwrap().iter().all(|a| *a == Asks::No), "{:?}", p.observer.asks.lock().unwrap());
    assert_eq!(p.observer.not_shown.load(SeqCst), 5, "each question that came all the same");
    assert!(p.observer.calls.lock().unwrap().iter().all(|(who, _)| who.starts_with("from afar: ")));
}

/// The phone's own id never leaves this PC, and the name that stands for it works in a call.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_id_of_the_phone_stays_here() {
    let mut r = Relay::start().await;
    let mut p = Pc::new(&r);
    p.on();
    let mut c = r.link().await;
    let e = ask(&mut c, 1, &p.key, "tools/call", json!({ "name": "setup", "arguments": { "action": "status", "phone": "x" } })).await.to_string();
    assert!(e.contains("no_phone") && !e.contains("0123456789ABCDEF"), "{e}");
    let alias = &e[e.find("\"phone-").unwrap() + 1..][..14];
    ask(&mut c, 2, &p.key, "tools/call", json!({ "name": "screen", "arguments": { "phone": alias } })).await;
    let calls = p.observer.calls.lock().unwrap();
    assert!(matches!(&calls[1].1, Call::Screen(s) if s.phone.as_deref() == Some(UDID)), "{:?}", calls[1].1);
}

/// What the user reads in a question and in the log. Each caller stands there under the own name, never under one from this PC.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn callers_from_afar_are_marked_and_told_apart() {
    let mut r = Relay::start().await;
    let mut p = Pc::new(&r);
    p.on();
    let mut c = r.link().await;
    let names = [format!("claude-code{}", " ".repeat(90)), "a".repeat(100), "claude.ai".into(), "\u{202e}edoc".into()];
    for (i, n) in names.iter().enumerate() {
        ask(&mut c, i as u64 + 1, &p.key, "tools/call", json!({ "name": "phones", "arguments": {}, "_meta": { "io.modelcontextprotocol/clientInfo": { "name": n, "version": "1" } } })).await;
    }
    ask(&mut c, 9, &p.key, "tools/call", json!({ "name": "phones", "arguments": {} })).await;
    let seen: Vec<String> = p.observer.calls.lock().unwrap().iter().map(|c| c.0.clone()).collect();
    assert_eq!(seen, ["from afar: claude-code".to_string(), format!("from afar: {}", "a".repeat(40)), "from afar: claude.ai".into(), "from afar: ?edoc".into(), "from afar: somebody without a name".into()]);
    // whatever number of names somebody makes up
    for i in 0..12u64 {
        ask(&mut c, 20 + i, &p.key, "tools/call", json!({ "name": "phones", "arguments": {}, "_meta": { "io.modelcontextprotocol/clientInfo": { "name": format!("n{i}"), "version": "1" } } })).await;
    }
    let calls = p.observer.calls.lock().unwrap();
    let all: std::collections::HashSet<_> = calls.iter().map(|c| c.0.clone()).collect();
    assert!(all.len() == 9 && all.contains("from afar: several others") && all.iter().all(|n| n.starts_with("from afar: ")), "{all:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn off_ends_one_that_hangs() {
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtSuspendProcess(process: *mut std::ffi::c_void) -> i32;
    }
    use std::os::windows::io::AsRawHandle;
    let mut r = Relay::start().await;
    let mut p = Pc::new(&r);
    p.on();
    let _c = r.link().await;
    // SAFETY: our own child.
    unsafe { assert_eq!(NtSuspendProcess(p.link.as_ref().unwrap().as_raw_handle()), 0) };
    let (code, s) = p.run(&["remote", "off"]);
    assert!(code == 0 && s.contains("Remote access is off"), "{s}");
    p.ended();
}

/// An agent's shell is no terminal.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_can_not_turn_it_on_or_get_a_key() {
    let mut r = Relay::start().await;
    let p = Pc::new(&r);
    let before = std::fs::read(p.store.keys_file()).unwrap();
    for a in [&["remote", "on"][..], &["remote", "on", "sam"], &["remote", "on", "sam", "--relay", "relay.test"], &["remote", "new-key"], &["remote", "give-up"]] {
        let (code, s) = p.run(a);
        assert!(code == 1 && s.contains("a person at a terminal") && s.contains("only the user can do this") && !s.contains("imk_"), "{a:?}: {s}");
    }
    assert!(p.store.on().is_none() && std::fs::read(p.store.keys_file()).unwrap() == before);
    // the background process alone does nothing either
    assert_eq!(p.run(&["remote-link"]).0, 0);
    r.nobody(Duration::from_millis(300)).await;
    assert_eq!(p.run(&["remote", "nonsense"]).0, 2);
}

/// With a phone behind it, whose every input is counted: what is refused sends none. The program itself moves the pointer now and then to
/// keep the phone awake, and those are counted apart. `REFUSED_SECONDS` makes it as long, and with the pace, as in real use.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_call_sends_nothing_to_the_phone() {
    let long = std::env::var("REFUSED_SECONDS").ok().and_then(|s| s.parse().ok());
    let mut cfg = pc::quick();
    if long.is_none() {
        cfg.nudge = Duration::from_secs(1);
    }
    let sim = testkit::Sim::new(testkit::Config { model: testkit::Model::PLUS, ..Default::default() });
    let mut r = Relay::start().await;
    let mut p = Pc::with(&r, Arc::new(observer::Observer::new(pc::pc(vec![sim.clone()]), cfg)));
    p.on();
    let mut c = r.link().await;
    let asked = || sim.inputs() - sim.nudges();
    let first = asked();
    let a = ask(&mut c, 1, &p.key, "tools/call", json!({ "name": "batch", "arguments": { "actions": [{ "do": "open_app", "name": "Notes" }] } })).await;
    let before = asked();
    assert!(before > first, "the count sees what a call sends: {a}");
    let own = sim.nudges();
    let refused = [
        ("manage", json!({ "do": "uninstall", "app": "a.b", "confirm": true })),
        ("batch", json!({ "actions": [{ "do": "home" }, { "do": "swipe", "direction": "left", "confirm": true }] })),
        ("batch", json!({ "actions": [{ "do": "tap", "at": [0.5, 0.5] }, { "do": "system_menu", "item": "notification_center" }] })),
        ("device", json!({ "do": "notifications" })),
        ("setup", json!({ "action": "next" })),
    ];
    let (began, most, mut n) = (std::time::Instant::now(), Duration::from_secs(long.unwrap_or(5)), 0);
    while began.elapsed() < most {
        for (t, a) in &refused {
            n += 1;
            let v = ask(&mut c, n + 1, &p.key, "tools/call", json!({ "name": t, "arguments": a })).await.to_string();
            assert!(v.contains("not possible over the internet"), "{t} {a}: {v}");
            assert_eq!(asked(), before, "{t} {a} sent something");
            // the PC takes ten calls a second
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    }
    println!("{n} refused calls in {:?}: 0 inputs of theirs, {} of the program's own", began.elapsed(), sim.nudges() - own);
    assert!(sim.nudges() > own, "the program's own were counted apart");
}
