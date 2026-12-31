//! `iphone-mcp`: the MCP server, and the background process behind it.

mod approve;
mod checkup;
mod engine;
mod info;
mod launch;
mod lists;
mod observe;
mod person;
mod release;
mod remote;
mod session;
mod takeover;
mod uninstall;
mod view;

use std::time::Duration;

const HELP: &str = "\
iphone-mcp              the MCP server on stdin and stdout; an MCP client starts this
iphone-mcp config       how to add it to Claude Desktop and Claude Code
iphone-mcp doctor       checks everything from the cable to the pointer, and says what is wrong and the next step. It changes
                        nothing, and its text names nobody. doctor --tested: what was tried on a real iPhone
iphone-mcp shell        use the iPhone yourself: type commands, with completion
iphone-mcp do \"...\"     the same without a prompt, for scripts and programs (do --help has the options)
iphone-mcp start        turn it on again after a stop, and start the background process
iphone-mcp stop         turn it off at once: nothing more is sent, the background process ends, and no agent can start it until
                        you do, sign out or restart the PC. The iPhone stays on our USB driver. stop --finish lets the step
                        that runs end first, for 10 s at most
iphone-mcp pause        agents can look, but send nothing, until you resume; it outlasts a restart of the program
iphone-mcp resume       end the pause
                        pause \"<name>\" and resume \"<name>\" are for one of several iPhones; the others go on
iphone-mcp apps blocked the apps that agents get nothing of; `apps block <app>` adds one, `apps allow <app>` lets one through
iphone-mcp notes        what agents noted about apps; `notes delete <app> [number]` removes it
iphone-mcp view         watch the iPhone while an agent uses it, on a page in your browser that only this PC can open.
                        view --control: use the iPhone yourself from that page, with or without an AI
iphone-mcp activity     what agents did. --follow goes on, --since 10m (or 2h, 3d, 14:05, 2026-12-29) goes back that far
iphone-mcp approve      answer what waits for your yes: sending, calling, paying, booking and the like. approve --watch stays
                        open for the next ones
iphone-mcp release      give the iPhone back to iTunes and Apple Devices
iphone-mcp bench        how fast this PC does what needs no phone (bench --help has the options)
iphone-mcp remote       let MCP clients on the internet reach this PC, for 8 hours: remote on, off, status, new-key,
                        and give-up, which removes your name there for good
iphone-mcp uninstall    undo every change made to this PC (add --yes to skip the first question)
iphone-mcp observe      the background process that holds the phone; started when needed

After a stop or a pause of yours, start and resume ask you to type a number in a terminal, and refuse when an AI client opened
it. That keeps an agent from lifting it by the way. It can't keep out a program that opens a window and types there, or that
deletes where the stop is written down: it runs with your rights.";

const FIREWALL: setup::elevated::Firewall = setup::elevated::Firewall {
    allow: |exe| {
        airplay::firewall::allow(exe, false)?;
        // its program is gone, and a rule for a path that is free lets in whatever is put there
        winbase::before::exe_before(exe).map_or(Ok(()), |b| airplay::firewall::remove(&b).map(|_| ()))
    },
    remove: |exe| {
        airplay::firewall::remove(exe)?;
        winbase::before::exe_before(exe).map_or(Ok(()), |b| airplay::firewall::remove(&b).map(|_| ()))
    },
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
        [takeover::CLEAR] => takeover::clear_the_program(true).map_or_else(
            |left| {
                left.iter().for_each(|f| eprintln!("still in use: {}", f.display()));
                1
            },
            |()| 0,
        ),
        ["config"] => info::config(),
        ["doctor"] => checkup::run(),
        ["doctor", "--tested"] => checkup::tested(),
        ["shell"] => shell(),
        ["do", ..] => link(&format!("{} do", shell::PROGRAM)).map_or(1, |l| shell::run(l, &args[1..])),
        ["start"] => begin(),
        ["stop"] => stop(false),
        ["stop", "--finish"] => stop(true),
        ["pause"] => pause(true),
        ["resume"] => pause(false),
        ["pause", phone] => pause_one(phone, true),
        ["resume", phone] => pause_one(phone, false),
        ["view"] => view::open(true),
        ["view", "--address"] => view::open(false),
        ["view", "--control"] => view::control(),
        ["activity", rest @ ..] => view::activity(rest).unwrap_or_else(|| {
            eprintln!("{HELP}");
            2
        }),
        ["approve"] => approve::run(false),
        ["approve", "--watch"] => approve::run(true),
        ["release"] => release::run(),
        ["remote", rest @ ..] => remote::run(rest),
        [remote::VERB] => remote::link(),
        ["apps", "blocked"] => lists::blocked(),
        ["apps", "block", app @ ..] if !app.is_empty() => lists::set(&app.join(" "), true),
        ["apps", "allow", app @ ..] if !app.is_empty() => lists::set(&app.join(" "), false),
        ["notes"] => lists::notes(),
        ["notes", "delete", rest @ ..] if !rest.is_empty() => lists::delete(rest),
        ["bench", ..] => bench::main(&args[1..]),
        ["uninstall"] => uninstall::run(false, None),
        ["uninstall", "--yes"] => uninstall::run(true, None),
        ["uninstall", "--yes", "--left", file] => uninstall::run(true, Some(file)),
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
    // first of all, also when nothing runs: an agent's next call may be quicker than the end of this one
    let hold = pipe::hold::Hold::ours();
    let noted = hold.as_ref().is_some_and(|h| if finish { h.turn_off_after_step() } else { h.turn_off() }.is_ok());
    let code = end_it(finish, noted);
    hold.filter(|_| finish).inspect(|h| h.step_is_over());
    code
}

fn end_it(finish: bool, noted: bool) -> i32 {
    // longer than the observer allows itself for its end
    const WAIT: Duration = Duration::from_secs(70);
    if !noted {
        eprintln!("iphone-mcp: Windows did not take the note that it is off, so an agent's next call can start it again.");
    }
    // the version from before is meant, too, and first: it doesn't know the note
    if let Err(e) = takeover::end_it_now() {
        eprintln!("iphone-mcp: an older version still runs, and {e}. End {}.exe in Task Manager.", winbase::before::name().unwrap_or_default());
        return 1;
    }
    // it goes for builds that aren't older than itself
    let hello = pipe::Hello { client: "iphone-mcp stop".into(), build: u64::MAX };
    let c = match pipe::observer_pipe().map(|name| pipe::Connection::open(&name, &hello)) {
        Ok(Ok(c)) => Some(c),
        Ok(Err(pipe::ConnectError::Missing)) => None,
        Ok(Err(pipe::ConnectError::Stuck(pid))) => {
            if let Err(e) = pipe::win::end_process(pid) {
                eprintln!("iphone-mcp: the background process does not answer, and {e}. End iphone-mcp.exe in Task Manager.");
                return 1;
            }
            println!("It did not answer, so it was ended by force. It stays off until you run `iphone-mcp start`, sign out or restart the PC.");
            still_ours();
            return !noted as i32;
        }
        Ok(Err(pipe::ConnectError::Other(e))) | Err(e) => {
            eprintln!("iphone-mcp: {e}");
            return 1;
        }
    };
    if let Some(Err(e)) = c.as_ref().map(|c| if finish && c.end_after_step(WAIT) { Ok(()) } else { c.end_surely(WAIT) }) {
        eprintln!("It is still busy, and {e}. End iphone-mcp.exe in Task Manager.");
        return 1;
    }
    println!("Stopped.{} It stays off until you run `iphone-mcp start`, sign out or restart the PC.", if c.is_none() { " It was not running." } else { "" });
    still_ours();
    !noted as i32
}

fn begin() -> i32 {
    let hold = pipe::hold::Hold::ours();
    if let Some(h) = hold.as_ref().filter(|h| h.is_off()) {
        if let Err(e) = person::agrees("turn iphone-mcp on again", "start") {
            eprintln!("iphone-mcp: {e}");
            return 1;
        }
        h.turn_on();
    }
    match launch::observer() {
        Ok(()) => {
            let paused = hold.as_ref().is_some_and(|h| h.is_paused());
            println!("{}", if paused { "Started. Control is still paused: `iphone-mcp resume` ends that." } else { "Started. An MCP client can use it now." });
            0
        }
        Err(e) => {
            eprintln!("iphone-mcp: {e}");
            1
        }
    }
}

/// Written down first, so that it holds even if nobody answers; what runs then reads it. A process that doesn't confirm a pause
/// is ended: the next one starts paused.
fn pause(on: bool) -> i32 {
    let Some(h) = pipe::hold::Hold::ours() else {
        eprintln!("iphone-mcp: Windows names no folder for its data.");
        return 1;
    };
    if !on
        && h.is_paused()
        && let Err(e) = person::agrees("let agents control the iPhone again", "resume")
    {
        eprintln!("iphone-mcp: {e}");
        return 1;
    }
    if let Err(e) = h.pause(on) {
        eprintln!("iphone-mcp: this could not be written down: {e}");
        // what runs now would go on as before. A stop is more than was asked, and the safe side
        if on {
            eprintln!("So it is stopped instead.");
            stop(false);
        }
        return 1;
    }
    if let Err(code) = tell_of_pause(on) {
        return code;
    }
    println!("{}", if on { "Paused. Agents can look, but nothing is sent to the iPhone until you run `iphone-mcp resume`." } else { "Resumed. Agents can control the iPhone again." });
    let left: Vec<String> = h.paused_phones().into_iter().map(|p| p.1).collect();
    if !on && !left.is_empty() {
        println!("Still paused, each by itself: {}. `iphone-mcp resume \"<name>\"` ends that.", left.join(", "));
    }
    0
}

/// One of several iPhones.
fn pause_one(phone: &str, on: bool) -> i32 {
    let Some(h) = pipe::hold::Hold::ours() else {
        eprintln!("iphone-mcp: Windows names no folder for its data.");
        return 1;
    };
    let is = |id: &str, name: &str| id.eq_ignore_ascii_case(phone) || name.eq_ignore_ascii_case(phone);
    let here = phones_now();
    let hits: Vec<_> = here.iter().flatten().filter(|p| is(&p.0, &p.1)).cloned().chain(h.paused_phones().into_iter().filter(|p| is(&p.0, &p.1))).collect();
    let mut ids: Vec<_> = hits.iter().filter(|p| !p.0.is_empty()).map(|p| &p.0).collect();
    ids.dedup();
    if ids.len() > 1 {
        eprintln!("iphone-mcp: more than one iPhone is called \"{phone}\". Use its id: {}", ids.iter().map(|i| i.as_str()).collect::<Vec<_>>().join(", "));
        return 1;
    }
    let found = hits.iter().find(|p| !p.0.is_empty()).or(hits.first()).cloned();
    if found.is_none() && here.is_none() {
        // a name that is written down unproven could be one that no iPhone has, and the user would rely on it
        match on {
            true => eprintln!("iphone-mcp: the background process doesn't run or doesn't answer, so nobody can tell whether an iPhone is called \"{phone}\". Nothing was changed; `iphone-mcp pause` pauses all."),
            false => eprintln!("iphone-mcp: no iPhone called \"{phone}\" is paused. Nothing was changed."),
        }
        return 1;
    }
    if let (None, Some(all)) = (&found, &here) {
        let names: Vec<_> = all.iter().map(|p| format!("\"{}\"", p.1)).collect();
        eprintln!("iphone-mcp: no iPhone is called \"{phone}\". Known here: {}. Nothing was changed; `iphone-mcp pause` pauses all.", if names.is_empty() { "none".into() } else { names.join(", ") });
        return 1;
    }
    let (id, name) = found.unwrap_or_default();
    if !on && !h.paused_phones().iter().any(|p| !p.0.is_empty() && p.0.eq_ignore_ascii_case(&id) || p.0.is_empty() && p.1.eq_ignore_ascii_case(&name)) {
        println!("\"{name}\" was not paused by its name.{}", if h.is_paused() { " Everything is paused: `iphone-mcp resume` ends that." } else { "" });
        return 0;
    }
    if !on && let Err(e) = person::agrees(&format!("let agents control \"{name}\" again"), &format!("resume \"{name}\"")) {
        eprintln!("iphone-mcp: {e}");
        return 1;
    }
    if let Err(e) = h.pause_phone(&id, &name, on) {
        eprintln!("iphone-mcp: this could not be written down: {e}");
        return 1;
    }
    if let Err(code) = tell_of_pause(on) {
        return code;
    }
    match on {
        true => println!("Paused \"{name}\". Nothing is sent to it until you run `iphone-mcp resume \"{name}\"`. Other iPhones go on."),
        false if h.is_paused() => println!("Done, but everything is still paused: `iphone-mcp resume` ends that."),
        false => println!("Resumed. Agents can control \"{name}\" again."),
    }
    0
}

/// Id and name of the iPhones that the background process knows. None: it doesn't run, and isn't started for this.
fn phones_now() -> Option<Vec<(String, String)>> {
    let hello = pipe::Hello { client: "iphone-mcp pause".into(), build: 0 };
    let c = pipe::Connection::open(&pipe::observer_pipe().ok()?, &hello).ok()?;
    let a = c.call(proto::wire::Call::Phones(Default::default())).ok()?;
    let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_owned();
    Some(a.body["phones"].as_array()?.iter().map(|p| (text(&p["id"]), text(&p["name"]))).collect())
}

/// What was written down holds from now on. Err: the exit code.
fn tell_of_pause(on: bool) -> Result<(), i32> {
    // the version from before may know no pause
    if on && let Err(e) = takeover::end_it_now() {
        eprintln!("It is written down, but an older version still runs, and {e}. End {}.exe in Task Manager.", winbase::before::name().unwrap_or_default());
        return Err(1);
    }
    const CONFIRM: Duration = Duration::from_secs(5);
    // ending an older or a newer build is within the user's word, too
    let hello = pipe::Hello { client: "iphone-mcp pause".into(), build: u64::MAX };
    let told = match pipe::observer_pipe().map(|name| pipe::Connection::open(&name, &hello)) {
        Ok(Ok(c)) => match c.decided(CONFIRM) {
            true => Ok(()),
            false if on => c.end_surely(CONFIRM).map(|()| println!("The background process did not confirm it, so it was ended. The next one starts paused.")),
            false => Err("it does not answer".into()),
        },
        Ok(Err(pipe::ConnectError::Missing)) => Ok(()),
        Ok(Err(pipe::ConnectError::Stuck(pid))) if on => pipe::win::end_process(pid).map(|()| println!("The background process did not answer, so it was ended. The next one starts paused.")),
        Ok(Err(pipe::ConnectError::Stuck(_))) => Err("it does not answer".into()),
        Ok(Err(pipe::ConnectError::Other(e))) | Err(e) => Err(e),
    };
    if let Err(e) = told {
        eprintln!("It is written down, but the background process that runs now did not take it: {e}. `iphone-mcp stop` ends it.");
        return Err(1);
    }
    Ok(())
}

/// For an agent's call. What the user starts themselves isn't asked.
pub(crate) fn start_for_agent() -> proto::Result<()> {
    match pipe::hold::Hold::ours().and_then(|h| h.refusal()) {
        Some(e) => Err(e),
        None => launch::ready(),
    }
}

/// For a person or a script. It starts the background process like an agent's call, and not against the user's `stop`.
fn link(client: &str) -> Option<shell::link::Link> {
    let start = || start_for_agent().map_err(|mut e| {
        if e.code == proto::Code::NotPermitted {
            e.detail = shell::say::off();
        }
        e
    });
    match pipe::observer_pipe() {
        Ok(name) => Some(shell::link::Link::new(name, pipe::build_id(), client, start)),
        Err(e) => {
            eprintln!("iphone-mcp: {e}");
            None
        }
    }
}

fn shell() -> i32 {
    let Some(l) = link(&format!("{} shell", shell::PROGRAM)) else { return 1 };
    let history = winbase::setup::sys::local_app_data().map(|d| d.join("iphone-mcp").join(winbase::instance::file_name("shell-history.txt")));
    let run = |word: &str| {
        match word {
            "pause" => pause(true),
            "resume" => pause(false),
            "stop" => stop(false),
            _ => begin(),
        };
    };
    shell::shell(l, history.as_deref(), shell::Program { names: &["pause", "resume", "stop", "start"], run: &run })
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
