//! The MCP server on stdin and stdout, with a simulated phone in a state that a task needs, for trials of the tool list
//! with a real agent. No faults and nothing random. `TRIAL_TASK` names the task, `TRIAL_LOG` a file that gets one line per
//! call and, whenever the phone changed, what it looks like: whether a task is solved is told from that.

#[path = "../tests/common/mod.rs"]
mod common;

use std::io::{BufRead, Write};
use std::sync::Arc;
use std::time::Instant;

use common::{client, pc};
use observer::blocked::Blocked;
use observer::knowledge::Notes;
use observer::{Config, Observer};
use pipe::Service;
use proto::Notification;
use serde_json::{Value, json};
use testkit::{Popup, Sim, Ui};

fn said(id: u32, app: &str, title: &str, message: &str) -> Notification {
    Notification {
        id,
        app_id: format!("com.example.{}", app.to_lowercase()),
        app: app.into(),
        title: title.into(),
        subtitle: String::new(),
        message: message.into(),
        date: "20261227T094100".into(),
        category: "other".into(),
        pre_existing: false,
        positive: None,
        negative: Some("Clear".into()),
    }
}

/// Where the task begins.
fn begin(sim: &Sim, task: &str) {
    match task {
        // a Home Screen without names, which ends in "not sure"
        "unsure" => sim.ui(|u| u.nameless = true),
        "popup" => sim.ui(|u| {
            u.open_app("Settings");
            u.popup = Some(Popup::new("Rate this app?", "It helps other people.", &["Not Now", "Rate"]));
        }),
        "bank" | "parcel" => {
            sim.share_notifications(true);
            sim.notify(said(1, "Bank", "Card payment", "You paid 12.40 at the bakery"));
            sim.notify(said(2, "Parcel", "On its way", "Your parcel arrives on Tuesday between 9 and 11"));
        }
        _ => {}
    }
}

fn state(u: &Ui) -> Value {
    json!({
        "place": format!("{:?}", u.place), "stack": u.stack, "on": u.on.iter().collect::<Vec<_>>(), "note": u.note, "url": u.url,
        "popup": u.popup.is_some(), "answered": u.answered, "closed": u.closed, "system": u.system, "counts": u.counts, "query": u.query,
        "touches": u.touches, "locked": u.locked()
    })
}

fn main() {
    let task = std::env::var("TRIAL_TASK").unwrap_or_default();
    let mut log = std::env::var("TRIAL_LOG").ok().map(|p| std::fs::OpenOptions::new().create(true).append(true).open(p).expect("TRIAL_LOG"));
    let mut note = |v: Value| {
        if let Some(f) = &mut log {
            let _ = writeln!(f, "{v}");
        }
    };
    let sim = Sim::new(testkit::Config::default());
    begin(&sim, &task);
    // nothing blocked, and nothing of this PC's user: some tasks go through Settings and the Bank app's notifications
    let cfg = Config { blocked: Blocked::none(), notes: Notes::none(), ..Config::default() };
    let obs = Arc::new(Observer::new(pc(vec![sim.clone()]), cfg));
    let me = client(1, "trial");
    let mut before = Value::Null;
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let Ok(q) = serde_json::from_str::<Value>(&line) else { continue };
        let Some(id) = q.get("id") else { continue };
        let answer = match q["method"].as_str() {
            Some("initialize") => json!({
                "protocolVersion": q["params"]["protocolVersion"], "capabilities": { "tools": {} },
                "serverInfo": { "name": "iphone-mcp", "version": "0" }, "instructions": mcp::text::instructions()
            }),
            Some("tools/list") => json!({ "tools": mcp::tools::SET.tools }),
            Some("tools/call") => {
                let (name, args) = (q["params"]["name"].as_str().unwrap_or_default(), &q["params"]["arguments"]);
                let t = Instant::now();
                let r = serde_json::to_value(answer(&obs, &me, name, args)).unwrap_or_default();
                let kinds: Vec<_> = r["content"].as_array().into_iter().flatten().map(|c| c["text"].as_str().map_or(json!("picture"), |t| json!(t))).collect();
                note(json!({ "tool": name, "args": args, "ms": t.elapsed().as_millis() as u64, "content": kinds, "error": r["isError"] }));
                let now = json!({ "state": sim.ui(|u| state(u)), "calls": sim.calls() });
                if now != before {
                    note(now.clone());
                    before = now;
                }
                r
            }
            _ => json!({}),
        };
        println!("{}", json!({ "jsonrpc": "2.0", "id": id, "result": answer }));
        let _ = std::io::stdout().flush();
    }
    std::process::exit(0);
}

fn answer(obs: &Observer, me: &pipe::Client, name: &str, args: &Value) -> impl serde::Serialize + use<> {
    use mcp::render;
    use mcp::tools::{self, Asked};
    match tools::ask(name, args.as_object().cloned()) {
        None => render::plain(format!("there is no tool {name}")),
        Some(Err(e)) => render::error(&e),
        Some(Ok(Asked::Help(t))) => render::plain(t),
        Some(Ok(Asked::Call { call, limit })) => {
            let shape = render::Shape::of(&call, limit);
            render::shaped(shape, obs.call(me, *call, &|_, _, _| {}, &|| false))
        }
    }
}
