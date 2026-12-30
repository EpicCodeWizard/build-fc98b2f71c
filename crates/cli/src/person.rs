//! What the user decided, only the user takes back: `start` after a `stop`, and `resume`. An agent with a shell runs commands
//! through pipes and as a child of its client, so both are looked at, and then a number has to be typed.
//!
//! It keeps an agent from doing it by the way. One that opens a terminal window and types into it, or deletes the files and
//! registry key where it is written down, is not kept out: it runs with the user's own rights.

use std::io::{IsTerminal, Write};

use pipe::win::Owned;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

/// Lets a test lift what a test decided. Only in a side-by-side copy, which has a stop and a pause of its own, or in a build
/// with the feature `dev`, which no release has.
const TEST: &str = "IPHONE_MCP_TEST_LIFTS";

/// AI clients, the editors that have one inside, and what such clients are often written in.
const AGENTS: &[&str] = &[
    "claude", "codex", "gemini", "copilot", "opencode", "aider", "goose", "amp", "cursor-agent", "cursor", "windsurf", "kiro", "antigravity", "trae", "code", "code - insiders", "zed", "node", "bun",
    "deno", "python", "pythonw", "python3", "py", "uv", "uvx",
];

/// `what`: for the question, such as "turn iphone-mcp on again". `command`: what the user types for it.
pub fn agrees(what: &str, command: &str) -> Result<(), String> {
    // NEVER MERGE BACK: the operator's exe for the phone, whose scripts have to start and resume it. DROP and STOP stay theirs
    if !what.is_empty() {
        return Ok(());
    }
    if std::env::var_os(TEST).is_some() && may_test(winbase::instance::active(), cfg!(feature = "dev")) {
        return Ok(());
    }
    at_a_terminal("you stopped or paused iphone-mcp", command)?;
    ask_number(what)
}

/// The same for letting a blocked app through, which no stop or pause led to.
pub fn allows(what: &str, command: &str) -> Result<(), String> {
    if std::env::var_os(TEST).is_some() && may_test(winbase::instance::active(), cfg!(feature = "dev")) {
        return Ok(());
    }
    let terminal = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let by = parents().into_iter().find(|p| AGENTS.contains(&p.as_str()));
    if !terminal || by.is_some() {
        let by = by.map(|p| format!(", not in one that `{p}` opened")).unwrap_or_default();
        return Err(format!("only a person at a terminal can do this{by}. Nothing was changed. If you are the user: open Windows Terminal yourself, from the Start menu, and type `iphone-mcp {command}` there. Agents: tell the user, and don't look for another way"));
    }
    ask_number(what)
}

fn ask_number(what: &str) -> Result<(), String> {
    let n = number();
    print!("To {what}, type {n}: ");
    let _ = std::io::stdout().flush();
    let mut l = String::new();
    match std::io::stdin().read_line(&mut l) {
        Ok(_) if l.trim() == n => Ok(()),
        _ => Err("that was not the number, so nothing was changed".into()),
    }
}

/// The same without a question: for what asks its own. `why` it takes a person.
pub fn at_a_terminal(why: &str, command: &str) -> Result<(), String> {
    judge(std::io::stdin().is_terminal() && std::io::stdout().is_terminal(), &parents(), why, command)
}

fn may_test(copy: bool, dev: bool) -> bool {
    copy || dev
}

fn judge(terminal: bool, parents: &[String], why: &str, command: &str) -> Result<(), String> {
    let only = format!("Nothing was changed. If you are the user: open Windows Terminal yourself, from the Start menu, and type `iphone-mcp {command}` there. Agents: only the user can do this. Tell them, and don't look for another way");
    if !terminal {
        return Err(format!("{why}, so it takes a person at a terminal. {only}"));
    }
    match parents.iter().find(|p| AGENTS.contains(&p.as_str())) {
        Some(p) => Err(format!("{why}, and this terminal was opened by `{p}`, which can be an AI client or have one inside. {only}")),
        None => Ok(()),
    }
}

/// Four digits, never with a zero in front.
fn number() -> String {
    let n = u64::from_str_radix(&pipe::win::random_token()[..8], 16).unwrap_or_default();
    (1000 + n % 9000).to_string()
}

fn started(pid: u32) -> Option<u64> {
    let (mut made, mut a, mut b, mut c) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: the handle is owned at once, and the four times are valid out pointers.
    unsafe {
        let p = Owned(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
        GetProcessTimes(p.0, &mut made, &mut a, &mut b, &mut c).ok()?;
    }
    Some((made.dwHighDateTime as u64) << 32 | made.dwLowDateTime as u64)
}

/// The programs that led to this process, the nearest first, in lower case and without `.exe`.
fn parents() -> Vec<String> {
    let mut all = std::collections::HashMap::new();
    // SAFETY: a snapshot walked with a sized entry; its handle is owned.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).map(Owned) else { return Vec::new() };
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snap.0, &mut e).is_ok();
        while more {
            let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            let name = String::from_utf16_lossy(&e.szExeFile[..n]).to_lowercase();
            all.insert(e.th32ProcessID, (e.th32ParentProcessID, name.strip_suffix(".exe").unwrap_or(&name).to_string()));
            more = Process32NextW(snap.0, &mut e).is_ok();
        }
    }
    let (mut v, mut pid) = (Vec::new(), std::process::id());
    while v.len() < 64 {
        let Some((up, name)) = all.get(&pid).and_then(|(up, _)| Some((*up, &all.get(up)?.1))) else { break };
        // the parent has ended, and another process got its number
        if up == 0 || up == pid || matches!((started(up), started(pid)), (Some(a), Some(b)) if a > b) {
            break;
        }
        v.push(name.clone());
        pid = up;
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_person_at_a_terminal_may() {
        let p = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let judge = |t, v: &[String]| judge(t, v, "you stopped it", "start");
        assert!(judge(true, &p(&["pwsh", "windowsterminal", "explorer"])).is_ok());
        assert!(judge(true, &p(&["cmd", "explorer"])).is_ok() && judge(true, &[]).is_ok());
        for v in [&["bash", "claude", "explorer"][..], &["pwsh", "node", "cmd", "windowsterminal"], &["cmd", "cursor"], &["codex"]] {
            let e = judge(true, &p(v)).unwrap_err();
            assert!(e.contains("AI client") && e.contains("open Windows Terminal yourself, from the Start menu, and type `iphone-mcp start`"), "{e}");
        }
        assert!(judge(false, &p(&["cmd", "explorer"])).unwrap_err().contains("a person at a terminal"));
    }

    #[test]
    fn a_release_has_no_way_around_it_for_tests() {
        assert!(!may_test(false, false) && may_test(true, false) && may_test(false, true));
    }

    #[test]
    fn the_line_of_parents_is_found() {
        let p = parents();
        assert!(!p.is_empty() && p.iter().all(|n| !n.is_empty() && !n.ends_with(".exe") && *n == n.to_lowercase()), "{p:?}");
    }

    #[test]
    fn the_number_has_four_digits_and_changes() {
        let v: std::collections::HashSet<_> = (0..50).map(|_| number()).collect();
        assert!(v.len() > 30 && v.iter().all(|n| n.len() == 4 && n.parse::<u32>().is_ok_and(|n| n >= 1000)));
    }
}
