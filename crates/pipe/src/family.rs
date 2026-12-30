//! Which program started which. An agent that has a shell can start `iphone-mcp approve` itself, and its answer isn't the
//! user's. This finds the plain cases; a program that wants to hide where it comes from can.

use std::collections::HashMap;

use windows::Win32::Foundation::{CloseHandle, FILETIME};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
use windows::Win32::System::Threading::GetProcessTimes;

use crate::win::open_process;

/// They only pass on what somebody else started.
const SHELLS: [&str; 9] = ["cmd.exe", "powershell.exe", "pwsh.exe", "bash.exe", "sh.exe", "wsl.exe", "conhost.exe", "npx.exe", "uvx.exe"];
/// Everything the user starts comes from one of these, their agents and their own shells alike.
const COMMON: [&str; 9] = ["explorer.exe", "windowsterminal.exe", "openconsole.exe", "wt.exe", "svchost.exe", "services.exe", "sihost.exe", "userinit.exe", "winlogon.exe"];
const DEEP: usize = 32;

struct Process {
    parent: u32,
    name: String,
}

struct Family {
    all: HashMap<u32, Process>,
    born: fn(u32) -> Option<u64>,
}

fn born(pid: u32) -> Option<u64> {
    let p = open_process(pid).ok()?;
    let mut t = [FILETIME::default(); 4];
    let [a, b, c, d] = &mut t;
    // SAFETY: a process handle with query access and four valid out pointers.
    unsafe { GetProcessTimes(p.0, a, b, c, d) }.ok()?;
    Some((t[0].dwHighDateTime as u64) << 32 | t[0].dwLowDateTime as u64)
}

impl Family {
    fn now() -> Option<Family> {
        let mut all = HashMap::new();
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        // SAFETY: a snapshot that is closed once, and an entry that says its size.
        unsafe {
            let s = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
            let mut more = Process32FirstW(s, &mut e).is_ok();
            while more {
                let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
                all.insert(e.th32ProcessID, Process { parent: e.th32ParentProcessID, name: String::from_utf16_lossy(&e.szExeFile[..n]).to_lowercase() });
                more = Process32NextW(s, &mut e).is_ok();
            }
            let _ = CloseHandle(s);
        }
        Some(Family { all, born })
    }

    /// The process, who started it, and so on. A number that was given away again to a younger process ends it.
    fn line(&self, pid: u32) -> Vec<u32> {
        let mut v = vec![pid];
        while v.len() < DEEP {
            let me = v[v.len() - 1];
            let Some(up) = self.all.get(&me).map(|p| p.parent).filter(|p| *p > 4 && !v.contains(p) && self.all.contains_key(p)) else { break };
            if let (Some(a), Some(b)) = ((self.born)(up), (self.born)(me))
                && a > b
            {
                break;
            }
            v.push(up);
        }
        v
    }

    /// The program that an MCP server works for: who started it, shells between them left out.
    fn agent(&self, server: u32) -> Option<u32> {
        let named = |p: &u32, v: &[&str]| self.all.get(p).is_some_and(|x| v.contains(&&*x.name));
        self.line(server).into_iter().skip(1).find(|p| !named(p, &SHELLS)).filter(|p| !named(p, &COMMON))
    }
}

impl Family {
    fn from_agent(&self, pid: u32, server: u32) -> Option<bool> {
        if !self.all.contains_key(&pid) || !self.all.contains_key(&server) {
            return None;
        }
        let up = self.line(pid);
        if up.contains(&server) || self.agent(server).is_some_and(|a| up.contains(&a)) {
            return Some(true);
        }
        // whoever started it may have ended in between, and that hides where it comes from
        up.iter().any(|p| self.all.get(p).is_some_and(|x| COMMON.contains(&&*x.name))).then_some(false)
    }
}

impl Family {
    /// `pid` is a server that something else than the program of `other` itself started, below that program: a script of its agent.
    fn from_a_script(&self, pid: u32, other: u32) -> bool {
        let Some(agent) = self.agent(other) else { return false };
        let up = self.line(pid);
        let Some(at) = up.iter().position(|p| *p == agent) else { return false };
        // these stand between a program and the servers in its settings
        const USUAL: [&str; 4] = ["cmd.exe", "conhost.exe", "npx.exe", "uvx.exe"];
        up[1..at.max(1)].iter().any(|p| self.all.get(p).is_none_or(|x| !USUAL.contains(&&*x.name)))
    }
}

/// Whether one of the programs of `others` has a script between itself and the server `pid`.
pub fn from_a_script_of(pid: u32, others: &[u32]) -> bool {
    !others.is_empty() && Family::now().is_some_and(|f| others.iter().any(|o| *o != pid && f.from_a_script(pid, *o)))
}

/// Whether `pid` was started by the program that `server` works for. None: it can't be told.
pub fn from_agent_of(pid: u32, server: u32) -> Option<bool> {
    Family::now()?.from_agent(pid, server)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn family(v: &[(u32, u32, &str)]) -> Family {
        Family { all: v.iter().map(|(p, up, n)| (*p, Process { parent: *up, name: n.to_string() })).collect(), born: |p| Some(p as u64) }
    }

    #[test]
    fn a_shell_of_the_agent_is_the_agent_and_the_users_is_not() {
        let f = family(&[
            (10, 1, "explorer.exe"),
            (20, 10, "windowsterminal.exe"),
            (30, 20, "pwsh.exe"),
            (40, 30, "claude.exe"),
            (50, 40, "cmd.exe"),
            (60, 50, "iphone-mcp.exe"),
            // the agent's own shell
            (70, 40, "bash.exe"),
            (80, 70, "iphone-mcp.exe"),
            // another tab of the same terminal
            (90, 20, "pwsh.exe"),
            (100, 90, "iphone-mcp.exe"),
            // its parent has ended
            (110, 105, "iphone-mcp.exe"),
        ]);
        assert_eq!(f.from_agent(110, 60), None);
        assert_eq!(f.agent(60), Some(40));
        assert_eq!((f.from_agent(80, 60), f.from_agent(100, 60)), (Some(true), Some(false)));
        // a server the user started from a shell: nobody to suspect
        assert_eq!(f.agent(100), None);
    }

    #[test]
    fn a_server_that_a_script_of_the_agent_started_is_no_program_of_the_user() {
        let f = family(&[
            (10, 1, "explorer.exe"),
            (40, 10, "claude.exe"),
            (60, 40, "iphone-mcp.exe"),
            // a second window of the same program, once through cmd
            (61, 40, "iphone-mcp.exe"),
            (62, 40, "cmd.exe"),
            (63, 62, "iphone-mcp.exe"),
            // its agent's shell with a script, and without one
            (70, 40, "bash.exe"),
            (80, 70, "python.exe"),
            (90, 80, "iphone-mcp.exe"),
            (91, 70, "iphone-mcp.exe"),
            // another program of the user
            (45, 10, "cursor.exe"),
            (95, 45, "iphone-mcp.exe"),
        ]);
        assert_eq!([61, 63, 90, 91, 95].map(|p| f.from_a_script(p, 60)), [false, false, true, true, false]);
        assert!(!f.from_a_script(60, 90), "the user's own is not suspect because of the script's");
    }

    #[test]
    fn a_number_that_was_used_again_is_no_parent() {
        let f = family(&[(90, 1, "explorer.exe"), (40, 90, "claude.exe"), (30, 40, "iphone-mcp.exe")]);
        assert_eq!(f.line(30), [30], "its parent is younger than itself");
    }

    #[test]
    fn a_child_of_this_process_is_found() {
        let mut c = std::process::Command::new("cmd").args(["/c", "pause"]).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).spawn().unwrap();
        let r = from_agent_of(c.id(), std::process::id());
        drop(c.stdin.take());
        let _ = c.kill();
        let _ = c.wait();
        assert_eq!(r, Some(true));
        assert_eq!(from_agent_of(u32::MAX - 3, std::process::id()), None);
    }
}
