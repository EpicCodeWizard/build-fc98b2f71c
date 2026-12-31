//! Whether the user is at the browser that holds a connection of ours. A press on the page counts only if the window in front
//! belongs to it: an agent that works a browser in the background must not get through because the user types somewhere else.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::NetworkManagement::IpHelper::{GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, MIB_TCPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_CONNECTIONS};
use windows::Win32::Networking::WinSock::AF_INET;
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

/// The program at the other end of a connection within this PC, and those of the same name that it comes from: a browser has its
/// connections in a process of their own, and its windows in the one that started that. Empty: Windows doesn't say.
pub fn browser(theirs: SocketAddr, ours: SocketAddr) -> Vec<u32> {
    owner(theirs, ours).map(|pid| line(pid, &running())).unwrap_or_default()
}

/// The window in front is one of theirs.
pub fn is_in_front(browser: &[u32]) -> bool {
    let mut pid = 0;
    // SAFETY: a window that is gone by now gives 0, as does none.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)) };
    pid != 0 && browser.contains(&pid)
}

/// `pid` and those above it for as long as they have its name.
fn line(pid: u32, all: &HashMap<u32, (u32, String)>) -> Vec<u32> {
    let mut v = vec![pid];
    let Some((mut up, name)) = all.get(&pid).cloned() else { return v };
    while let Some((next, n)) = all.get(&up)
        && *n == name
        && !v.contains(&up)
    {
        v.push(up);
        up = *next;
    }
    v
}

/// Every program that runs: what started it, and its name.
fn running() -> HashMap<u32, (u32, String)> {
    struct Owned(HANDLE);
    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: made below, closed once.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
    let mut all = HashMap::new();
    // SAFETY: the entry says its size, and lives as long as the calls that fill it.
    unsafe {
        let Ok(s) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).map(Owned) else { return all };
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(s.0, &mut e).is_ok();
        while more {
            let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            all.insert(e.th32ProcessID, (e.th32ParentProcessID, String::from_utf16_lossy(&e.szExeFile[..n]).to_lowercase()));
            more = Process32NextW(s.0, &mut e).is_ok();
        }
    }
    all
}

fn owner(theirs: SocketAddr, ours: SocketAddr) -> Option<u32> {
    let mut size = 0;
    // whole rows, so that they lie as Windows wants them. More can come between the two calls
    let mut b: Vec<u64> = Vec::new();
    for _ in 0..5 {
        // SAFETY: the buffer has as many bytes as is said.
        let r = unsafe { GetExtendedTcpTable((!b.is_empty()).then(|| b.as_mut_ptr().cast()), &mut size, false, AF_INET.0 as u32, TCP_TABLE_OWNER_PID_CONNECTIONS, 0) };
        if r == 0 && !b.is_empty() {
            let t = b.as_ptr().cast::<MIB_TCPTABLE_OWNER_PID>();
            // SAFETY: Windows filled in that many rows, and said that they fit.
            let rows: &[MIB_TCPROW_OWNER_PID] = unsafe { std::slice::from_raw_parts((&raw const (*t).table).cast(), (*t).dwNumEntries as usize) };
            return rows.iter().find(|r| at(r.dwLocalAddr, r.dwLocalPort) == theirs && at(r.dwRemoteAddr, r.dwRemotePort) == ours).map(|r| r.dwOwningPid);
        }
        b = vec![0; size as usize / 8 + 128];
        size = (b.len() * 8) as u32;
    }
    None
}

/// Both lie in the order of the network.
fn at(ip: u32, port: u32) -> SocketAddr {
    SocketAddr::new(IpAddr::V4(u32::from_be(ip).into()), u16::from_be(port as u16))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_owner_of_a_connection_is_found() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let a = std::net::TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let (b, _) = l.accept().unwrap();
        let v = browser(b.peer_addr().unwrap(), b.local_addr().unwrap());
        assert_eq!(v[0], std::process::id());
        let theirs = a.local_addr().unwrap();
        assert!(browser(theirs, "127.0.0.1:1".parse().unwrap()).is_empty());
        assert!(!is_in_front(&[]));
    }

    #[test]
    fn only_programs_of_the_same_name_belong_to_it() {
        let all = [(1, 0, "explorer.exe"), (2, 1, "chrome.exe"), (3, 2, "chrome.exe"), (4, 1, "code.exe"), (5, 4, "msedge.exe"), (6, 6, "odd.exe")];
        let all = all.into_iter().map(|(p, up, n)| (p, (up, n.to_owned()))).collect();
        assert_eq!(line(3, &all), [3, 2]);
        assert_eq!(line(5, &all), [5]);
        assert_eq!(line(6, &all), [6]);
        assert_eq!(line(9, &all), [9]);
    }
}
