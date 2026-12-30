//! `iphone-mcp remote`: MCP clients on the internet reach this PC through a relay, while the user has it on.
//!
//! Turning it on and seeing the key are for the user alone: both need a terminal, which an agent's shell isn't. The key is
//! shown once and kept nowhere; there is only its hash.

use std::io::{IsTerminal, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pipe::hold::Hold;
use pipe::win::Single;
use remote::link::{Answering, Link, Reply, Report, Request};
use remote::register::{self, Refused};
use remote::store::{HOURS, Settings, Store, now};
use remote::{Relay, keys};

use crate::launch;

/// The background process that holds the link.
pub const VERB: &str = "remote-link";
const MUTEX: &str = r"Local\iphone-mcp.remote";
/// It looks twice a second whether it is still wanted.
const ENDS: Duration = Duration::from_secs(5);

const NOTICE: &str = "\
Remote access lets an MCP client reach this PC, and through it your iPhone, over the internet.

- It goes through a relay that somebody runs. While it is on, whoever runs or breaks into the relay can see what passes
  (pictures and text of your iPhone's screen) and could send commands.
- You get a key. Whoever has it can operate your iPhone while remote access is on. Put it only into your own client, never
  into a shared or team account, a chat or a screenshot. `iphone-mcp remote new-key` replaces it at once.
- What waits for your own yes can only be answered at this PC, by a person. Nobody there means no.
- Setup, installing and deleting apps, files, recordings, logs, and the tools for notifications and one-time codes don't work
  remotely. But whatever the screen shows can be seen, also a message or a code in a banner, and a tap can press any button
  that shows, also one that pays or deletes.
- It is off until you turn it on, and goes off by itself after 8 hours, with `iphone-mcp stop` and when the PC restarts.";

fn store() -> Result<Store, String> {
    let d = winbase::setup::sys::local_app_data().ok_or("Windows names no folder for its data")?;
    Ok(Store::new(&d.join("iphone-mcp"), winbase::instance::id()))
}

pub fn run(args: &[&str]) -> i32 {
    let done = match args {
        ["on"] => on(None, None),
        ["on", "--relay", r] => on(None, Some(r)),
        ["on", name] if !name.starts_with('-') => on(Some(name), None),
        ["on", name, "--relay", r] if !name.starts_with('-') => on(Some(name), Some(r)),
        ["off"] => off().map(|()| println!("Remote access is off.")),
        ["status"] | [] => status(),
        ["new-key"] => new_key(),
        ["give-up"] => give_up(),
        _ => {
            eprintln!("iphone-mcp remote on [name] [--relay address] | off | status | new-key | give-up");
            return 2;
        }
    };
    match done {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("iphone-mcp: {e}");
            1
        }
    }
}

/// An agent runs commands through pipes. It must not turn this on, nor see the key.
fn by_the_user(command: &str) -> Result<(), String> {
    crate::person::at_a_terminal("this opens the PC to the internet, or shows a secret", command)?;
    if winbase::package::redirected().is_some() {
        return Err("this runs in an app package that keeps its files apart. Use an ordinary terminal".into());
    }
    Ok(())
}

fn ask(question: &str) -> Result<String, String> {
    print!("{question}");
    let _ = std::io::stdout().flush();
    let mut l = String::new();
    match std::io::stdin().read_line(&mut l) {
        Ok(n) if n > 0 => Ok(l.trim().to_string()),
        _ => Err("nothing was changed".into()),
    }
}

fn single() -> Result<Option<Single>, String> {
    Single::take(&winbase::instance::name(MUTEX))
}

fn runs() -> bool {
    matches!(single(), Ok(None))
}

fn eventually(most: Duration, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + most;
    loop {
        if f() {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn on(name: Option<&str>, relay: Option<&str>) -> Result<(), String> {
    by_the_user("remote on")?;
    if Hold::ours().is_some_and(|h| h.is_off()) {
        return Err("iphone-mcp is turned off: run `iphone-mcp start` first".into());
    }
    let store = store()?;
    let known = store.settings()?;
    let s = match known {
        Some(s) if s.waiting.is_none() => {
            if name.is_some_and(|n| n != s.name) {
                return Err(format!("this PC is registered as {}. A name can't be changed", s.name));
            }
            if relay.is_some_and(|r| Relay::parse(r).map(|r| r.address()).as_ref() != Ok(&s.relay)) {
                return Err(format!("this PC is registered at {}", s.relay));
            }
            s
        }
        half => registration(&store, half, name, relay)?,
    };
    store.turn_on()?;
    if !runs() {
        // what doesn't run is not on
        launch::remote_link().inspect_err(|_| drop(store.turn_off()))?;
    }
    let up = eventually(Duration::from_secs(20), || store.state().connected || store.on().is_none());
    if store.on().is_none() {
        return Err(store.state().trouble.unwrap_or_else(|| "the background process ended at once".into()));
    }
    println!("Remote access is on for {HOURS} hours. `iphone-mcp remote off` ends it, `iphone-mcp remote status` shows the last calls.\nAddress: {}/{}/mcp", s.relay, s.name);
    if !up {
        println!("Not connected yet: {}.", store.state().trouble.unwrap_or_else(|| "the relay has not answered. It is tried again by itself".into()));
    }
    Ok(())
}

fn show_key(s: &Settings, key: &str) {
    println!(
        "\nThis is the key. It is shown only now, and can't be shown again:\n\n  {key}\n\n\
         In the MCP client add a connector with\n  address  {}/{}/mcp\n  header   Authorization: Bearer <the key>\n",
        s.relay, s.name
    );
}

/// Takes a name at the relay. `half`: an earlier try whose answer never came.
fn registration(store: &Store, half: Option<Settings>, name: Option<&str>, relay: Option<&str>) -> Result<Settings, String> {
    println!("{NOTICE}\n");
    if !matches!(ask("Do you want that? [y/N] ")?.to_ascii_lowercase().as_str(), "y" | "yes") {
        return Err("nothing was changed".into());
    }
    let mut s = match half {
        Some(s) => {
            println!("The last registration, as {}, got no answer. It is sent again.", s.name);
            s
        }
        None => {
            let relay = match relay {
                Some(r) => r.to_string(),
                None => match remote::RELAY {
                    Some(r) => r.to_string(),
                    None => ask("Address of the relay, from who runs it: ")?,
                },
            };
            let name = match name {
                Some(n) => n.to_string(),
                None => ask("Your name there (a-z, 0-9 and -, 3 to 32 characters; it becomes part of the address): ")?,
            };
            let (client, pc) = (keys::fresh(keys::CLIENT)?, keys::fresh(keys::PC)?);
            Settings { relay: Relay::parse(&relay)?.address(), name, client: keys::hash(&client), pc_key: pc, registered: None, waiting: Some(client) }
        }
    };
    let relay = Relay::parse(&s.relay)?;
    let invitation = ask("Invitation code: ")?;
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    loop {
        if !keys::name_fits(&s.name) {
            println!("A name has 3 to 32 characters from a-z, 0-9 and -, with no - at an end or doubled.");
            s.name = ask("Another name: ")?;
            continue;
        }
        // before it is sent: an answer that gets lost must not take the keys with it
        store.keep(&s)?;
        match rt.block_on(register::register(&relay, &s.name, &invitation, &s.client, &keys::hash(&s.pc_key))) {
            Ok(()) => break,
            Err(e @ (Refused::Taken | Refused::Name)) => {
                println!("{e}");
                s.name = ask("Another name: ")?;
            }
            Err(e @ (Refused::NoAnswer(_) | Refused::Later(_))) => {
                println!("{e}");
                if !matches!(ask("Try again? [Y/n] ")?.to_ascii_lowercase().as_str(), "" | "y" | "yes") {
                    return Err("not registered yet: `iphone-mcp remote on` goes on from here".into());
                }
            }
            Err(e) => {
                store.forget();
                return Err(e.to_string());
            }
        }
    }
    let key = s.waiting.take().unwrap_or_default();
    s.registered = Some(s.client);
    // shown first: if it can't be written down, the user still has what the relay knows
    show_key(&s, &key);
    store.keep(&s)?;
    Ok(s)
}

fn give_up() -> Result<(), String> {
    by_the_user("remote give-up")?;
    let store = store()?;
    let Some(s) = store.settings()?.filter(|s| s.waiting.is_none()) else { return Err("this PC has no name at a relay".into()) };
    println!(
        "This removes the name {} at {} for good. Its address and key stop working, and nobody can ever take this name again, not even you.\n\
         For remote access after that you need another name and a new invitation. To turn it off only for now: `iphone-mcp remote off`.",
        s.name, s.relay
    );
    if ask("To do it, type the name: ")? != s.name {
        return Err("that was not the name, so nothing was changed".into());
    }
    off()?;
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    rt.block_on(remote::link::give_up(&s)).map_err(|e| format!("the name is still there, and remote access is off. {e}"))?;
    store.forget();
    println!("The name {} is gone, and so are its keys on this PC. Remove the connector in your MCP client, too.", s.name);
    Ok(())
}

/// Also for `uninstall`. Anybody may turn it off.
pub fn off() -> Result<(), String> {
    let store = store()?;
    store.turn_off()?;
    if eventually(ENDS, || !runs()) {
        return Ok(());
    }
    // it hangs
    pipe::win::end_process(store.state().pid).map_err(|e| format!("the background process of remote access still runs, and {e}: end iphone-mcp.exe in Task Manager"))
}

/// The keys and all else about it. After [`off`].
pub fn forget() {
    if let Ok(s) = store() {
        if s.settings().is_ok_and(|s| s.is_some_and(|s| s.waiting.is_none())) {
            println!("Your name at the relay stays taken; who runs the relay can remove it. (`iphone-mcp remote give-up` does it before an uninstall.)");
        }
        s.forget();
    }
}

fn status() -> Result<(), String> {
    let store = store()?;
    let (on, state, runs) = (store.on(), store.state(), runs());
    let known = store.settings()?.filter(|s| s.waiting.is_none());
    let Some(s) = known else {
        println!("Remote access is not set up. `iphone-mcp remote on` does it.");
        return Ok(());
    };
    // the name is half of what a stranger needs
    if std::io::stdout().is_terminal() {
        println!("Address: {}/{}/mcp", s.relay, s.name);
    }
    match on.filter(|_| runs) {
        Some(o) => {
            let left = o.until.saturating_sub(now()).div_ceil(60);
            println!("On, {}. It goes off by itself in {} h {} min.", if state.connected { "connected" } else { "not connected" }, left / 60, left % 60);
        }
        None => println!("Off."),
    }
    if let Some(t) = &state.trouble {
        println!("{t}.");
    }
    if s.registered != Some(s.client) && state.confirmed != Some(s.client) {
        println!("The new key works once this PC has told the relay, which it does while remote access is on.");
    }
    if !state.calls.is_empty() {
        println!("Last remote calls:");
        for (at, what) in state.calls.iter().rev() {
            println!("  {} min ago: {what}", now().saturating_sub(*at) / 60);
        }
    }
    Ok(())
}

fn new_key() -> Result<(), String> {
    by_the_user("remote new-key")?;
    let store = store()?;
    let Some(mut s) = store.settings()?.filter(|s| s.waiting.is_none()) else { return Err("remote access is not set up: `iphone-mcp remote on` does it".into()) };
    let key = keys::fresh(keys::CLIENT)?;
    s.client = keys::hash(&key);
    // from here on this PC refuses the old one, whatever the relay does
    store.keep(&s)?;
    println!("The old key is dead.");
    show_key(&s, &key);
    println!("In claude.ai a connector can't get another key: remove it and add it again.");
    if store.on().is_some() && runs() {
        let told = eventually(Duration::from_secs(10), || store.state().confirmed == Some(s.client));
        println!("{}", if told { "The relay knows it: it works now.".into() } else { store.state().trouble.map_or("The relay has not confirmed it yet: `iphone-mcp remote status` shows when.".into(), |t| format!("{t}.")) });
    } else {
        println!("It works after the next `iphone-mcp remote on`.");
    }
    Ok(())
}

/// The background process: an ordinary client of the observer, with less allowed.
pub fn link() -> i32 {
    if winbase::elevate::above_the_user() {
        return launch::TOO_MUCH;
    }
    if winbase::package::redirected().is_some() {
        return launch::STILL_INSIDE;
    }
    // one that is just ending, or a command that looks whether one runs
    let mut held = None;
    eventually(Duration::from_secs(3), || {
        held = single().ok().flatten();
        held.is_some()
    });
    let (Some(_one), Ok(store), Ok(pipe)) = (held, store(), pipe::observer_pipe()) else { return 1 };
    let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return 1 };
    let report = Report::new(store.clone());
    let heard = report.clone();
    let http = mcp::remote::Http::new(mcp::Link::new(pipe, pipe::build_id(), crate::start_for_agent), Arc::new(move |tool| heard.called(tool)));
    let answer = Arc::new(move |r: Request| -> Answering {
        let http = http.clone();
        Box::pin(async move {
            let (status, json) = http.answer(r.headers, r.body).await;
            Reply { status, json }
        })
    });
    let allowed = Box::new(|| !Hold::ours().is_some_and(|h| h.is_off()));
    rt.block_on(Link { store, report, answer, allowed, pace: 1.0 }.run());
    // what still runs is cut off: the observer hears that this client is gone, and lets go of the phone
    rt.shutdown_background();
    0
}
