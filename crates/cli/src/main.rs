//! `iphone-mcp`: the MCP server, and the background process behind it.

mod engine;
mod info;
mod launch;
mod observe;
mod release;
mod session;
mod uninstall;

const HELP: &str = "\
iphone-mcp              the MCP server on stdin and stdout; an MCP client starts this
iphone-mcp config       how to add it to Claude Desktop and Claude Code
iphone-mcp doctor       what this PC and phone look like now; changes nothing
iphone-mcp start        turn it on again after a stop, and start the background process
iphone-mcp stop         turn it off at once: nothing more is sent, the background process ends, and no agent can start it until
                        you do, sign out or restart the PC. The iPhone stays on our USB driver. stop --finish lets the step
                        that runs end first, for 10 s at most
iphone-mcp pause        agents can look, but send nothing, until you resume; it outlasts a restart of the program
iphone-mcp resume       end the pause
iphone-mcp release      give the iPhone back to iTunes and Apple Devices
iphone-mcp bench        how fast this PC does what needs no phone (bench --help has the options)
iphone-mcp uninstall    undo every change made to this PC (add --yes to skip the first question)
iphone-mcp observe      the background process that holds the phone; started when needed";

const FIREWALL: setup::elevated::Firewall = setup::elevated::Firewall {
    allow: |exe| airplay::firewall::allow(exe, false),
    remove: |exe| airplay::firewall::remove(exe).map(|_| ()),
};

fn main() {
    // before anything loads a library: never from the current folder
    let _ = winbase::dll::harden_process();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let code = match a.as_slice() {
        [] => shim(),
        ["observe"] => observe::run(),
        [launch::OUTSIDE] => launch::outside(),
        [setup::elevated::VERB, rest @ ..] => setup::elevated::run(&rest.iter().map(|s| s.to_string()).collect::<Vec<_>>(), FIREWALL),
        ["config"] => info::config(),
        ["doctor"] => info::doctor(),
        ["start"] => begin(),
        ["stop"] => stop(false),
        ["stop", "--finish"] => stop(true),
        ["pause"] => pause(true),
        ["resume"] => pause(false),
        ["release"] => release::run(),
        ["bench", ..] => bench::main(&args[1..]),
        ["uninstall"] => uninstall::run(false),
        ["uninstall", "--yes"] => uninstall::run(true),
        ["help" | "--help" | "-h"] => {
            println!("{HELP}");
            0
        }
        ["version" | "--version" | "-V"] => {
            println!("iphone-mcp {}", env!("CARGO_PKG_VERSION"));
            0
        }
        _ => {
            eprintln!("{HELP}");
            2
        }
    };
    std::process::exit(code);
}

fn still_ours() {
    if !setup::driver::phones_on_ours().is_empty() {
        println!("The iPhone stays on iphone-mcp's USB driver, so iTunes and Apple Devices don't see it. `iphone-mcp release` gives it back.");
    }
}

/// Off, until the user starts it. `finish`: after the step that runs.
fn stop(finish: bool) -> i32 {
    use std::time::Duration;
    // longer than the observer allows itself for its end
    const WAIT: Duration = Duration::from_secs(70);
    // first of all, also when nothing runs: an agent's next call may be quicker than the end of this one
    let noted = pipe::hold::Hold::ours().is_some_and(|h| h.turn_off().is_ok());
    if !noted {
        eprintln!("iphone-mcp: Windows did not take the note that it is off, so an agent's next call can start it again.");
    }
    // it goes for builds that aren't older than itself
    let hello = pipe::Hello { client: "iphone-mcp stop".into(), build: u64::MAX };
    let c = match pipe::observer_pipe().map(|name| pipe::Connection::open(&name, &hello)) {
        Ok(Ok(c)) => Some(c),
        Ok(Err(pipe::ConnectError::Missing)) => None,
        Ok(Err(pipe::ConnectError::Other(e))) | Err(e) => {
            eprintln!("iphone-mcp: {e}");
            return 1;
        }
    };
    if c.as_ref().is_some_and(|c| if finish { !c.end_after_step(WAIT) } else { !c.end(Duration::ZERO, WAIT) }) {
        eprintln!("It is still busy. If it stays, end iphone-mcp.exe in Task Manager.");
        return 1;
    }
    println!("Stopped.{} It stays off until you run `iphone-mcp start`, sign out or restart the PC.", if c.is_none() { " It was not running." } else { "" });
    still_ours();
    !noted as i32
}

fn begin() -> i32 {
    let hold = pipe::hold::Hold::ours();
    if let Some(h) = &hold {
        h.turn_on();
    }
    match launch::observer() {
        Ok(()) => {
            let paused = hold.is_some_and(|h| h.is_paused());
            println!("{}", if paused { "Started. Control is still paused: `iphone-mcp resume` ends that." } else { "Started. An MCP client can use it now." });
            0
        }
        Err(e) => {
            eprintln!("iphone-mcp: {e}");
            1
        }
    }
}

/// Written down first, so that it holds even if nobody answers; what runs then reads it.
fn pause(on: bool) -> i32 {
    let Some(h) = pipe::hold::Hold::ours() else {
        eprintln!("iphone-mcp: Windows names no folder for its data.");
        return 1;
    };
    if let Err(e) = h.pause(on) {
        eprintln!("iphone-mcp: this could not be written down: {e}");
        return 1;
    }
    let hello = pipe::Hello { client: "iphone-mcp pause".into(), build: 0 };
    let told = match pipe::observer_pipe().map(|name| pipe::Connection::open(&name, &hello)) {
        Ok(Ok(c)) => c.decided(),
        Ok(Err(pipe::ConnectError::Missing)) => true,
        _ => false,
    };
    if !told {
        eprintln!("It is written down, but the background process that runs now did not take it: an older version, or a busy one. `iphone-mcp stop` stops it at once.");
        return 1;
    }
    println!("{}", if on { "Paused. Agents can look, but nothing is sent to the iPhone until you run `iphone-mcp resume`." } else { "Resumed. Agents can control the iPhone again." });
    0
}

/// For an agent's call. What the user starts themselves isn't asked.
fn start_for_agent() -> proto::Result<()> {
    match pipe::hold::Hold::ours().and_then(|h| h.refusal()) {
        Some(e) => Err(e),
        None => launch::ready(),
    }
}

fn shim() -> i32 {
    use std::io::IsTerminal;
    if std::io::stdin().is_terminal() {
        eprintln!("This is an MCP server and waits for a client on stdin. `iphone-mcp config` shows how to add it to one.");
    }
    let r = pipe::observer_pipe().and_then(|name| mcp::run(mcp::Link::new(name, pipe::build_id(), start_for_agent)));
    match r {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("iphone-mcp: {e}");
            1
        }
    }
}
