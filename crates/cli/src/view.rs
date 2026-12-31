//! `iphone-mcp view` and `iphone-mcp activity`: what the user can see of the agents' work.

use std::io::Write;
use std::time::Duration;

use ::view::activity;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{PCWSTR, w};

/// The address goes nowhere but to the browser: whoever has it can use the phone.
pub fn control() -> i32 {
    use std::io::IsTerminal;
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        eprintln!("iphone-mcp view --control works only for a person at a terminal. If you are an AI agent: ask the user to open a terminal and run this there.");
        return 2;
    }
    let Some(address) = address(true) else { return 1 };
    if !in_browser(&address) {
        eprintln!("iphone-mcp: Windows opened no browser. Set a default browser in Windows' settings and try again.");
        return 1;
    }
    println!("The page is open in your browser. \"Take control\" there pauses the AI, and it stays paused until you run `iphone-mcp resume`.");
    0
}

/// `browser` false: only prints the address.
pub fn open(browser: bool) -> i32 {
    let Some(address) = address(false) else { return 1 };
    if !browser {
        println!("{address}");
        return 0;
    }
    if !in_browser(&address) {
        println!("Windows opened no browser. Open this address on this PC. It works once, for two minutes:\n{address}");
        return 1;
    }
    println!("The page is open in your browser. It ends with the background process, or when nobody has looked at it for 10 minutes.");
    0
}

fn address(control: bool) -> Option<String> {
    let hello = pipe::Hello { client: "iphone-mcp view".into(), build: pipe::build_id() };
    pipe::observer_pipe()
        .map_err(|e| proto::Error::new(proto::Code::ObserverUnavailable, e))
        .and_then(|name| pipe::connect_or_start(&name, &hello, Default::default(), &crate::start_for_agent))
        .and_then(|c| c.view(control, Duration::from_secs(10)))
        .map_err(|e| eprintln!("iphone-mcp: {}{}", e.detail, e.user_action.map(|u| format!(". {u}")).unwrap_or_default()))
        .ok()
}

fn in_browser(address: &str) -> bool {
    let a = pipe::win::wide(address);
    // SAFETY: terminated strings that outlive the call.
    unsafe { ShellExecuteW(None, w!("open"), PCWSTR(a.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) }.0 as isize > 32
}

/// Without `--since`: so many lines.
const LAST: usize = 100;

/// None: not understood.
pub fn activity(args: &[&str]) -> Option<i32> {
    let (mut follow, mut since) = (false, None);
    let mut a = args.iter();
    while let Some(x) = a.next() {
        match *x {
            "--follow" | "-f" => follow = true,
            "--since" => since = Some(activity::parse_since(a.next()?, activity::now())?),
            _ => return None,
        }
    }
    let Some(file) = activity::file() else {
        eprintln!("iphone-mcp: this copy keeps no activity log.");
        return Some(1);
    };
    // from here on first, so that nothing falls between the two
    let mut more = activity::Follow::new(&file);
    let old = activity::read(&file, since.unwrap_or(0));
    let skip = if since.is_some() { 0 } else { old.len().saturating_sub(LAST) };
    if old.is_empty() && !follow {
        println!("{}", if since.is_some() { "Nothing since then." } else { "Nothing yet." });
    }
    let mut out = std::io::stdout().lock();
    let mut print = |v: &[proto::Activity]| v.iter().try_for_each(|a| writeln!(out, "{}", activity::line(a))).and_then(|()| out.flush()).is_ok();
    if !print(&old[skip..]) {
        return Some(0);
    }
    while follow {
        std::thread::sleep(Duration::from_millis(200));
        if !print(&more.more()) {
            break;
        }
    }
    Some(0)
}
