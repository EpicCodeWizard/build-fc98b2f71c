//! Who talks to lockdownd through us, and what it asks for, by name only: a program that pairs, or says that this PC is
//! not trusted, puts a question on the phone's screen. Looks at the bytes after they were passed on, up to the first of
//! TLS. Bodies hold keys and certificates: they are wiped, and nothing but names leaves this file.

use std::net::{SocketAddr, TcpStream};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::NetworkManagement::IpHelper::{GetExtendedTcpTable, MIB_TCPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_ALL};
use windows::Win32::Networking::WinSock::AF_INET;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows::Win32::System::Threading::{OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};

use crate::lockdown::{self, wipe};
use crate::plist;

/// A Pair request with its certificates is about 10 KB.
const MOST: usize = 128 << 10;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Seen {
    /// A request, and for SetValue the key.
    Ask(String),
    /// The rest is encrypted, or no lockdown at all.
    End(&'static str),
}

/// Puts requests together from what the client sends.
#[derive(Default)]
pub(super) struct Requests(Vec<u8>);

impl Drop for Requests {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

impl Requests {
    fn feed(&mut self, mut b: &[u8]) -> Vec<Seen> {
        let mut out = Vec::new();
        while !b.is_empty() {
            if self.0.is_empty() && b[0] == 0x16 {
                out.push(Seen::End("then TLS"));
                break;
            }
            // no more than this message, so that TLS after it is never looked at
            let want = self.0.first_chunk::<4>().map_or(4, |n| 4 + u32::from_be_bytes(*n) as usize);
            if want > MOST {
                out.push(Seen::End("then something else"));
                break;
            }
            let k = b.len().min(want - self.0.len());
            // room for all of it at once: a buffer that grows leaves copies behind
            self.0.reserve_exact(want - self.0.len());
            self.0.extend_from_slice(&b[..k]);
            b = &b[k..];
            if self.0.len() == want && want > 4 {
                out.push(Seen::Ask(name(&self.0[4..])));
                wipe(&mut self.0);
                self.0.clear();
            } else if self.0 == [0; 4] {
                out.push(Seen::End("then something else"));
                break;
            }
        }
        out
    }
}

fn name(body: &[u8]) -> String {
    let short = |s: &str| s.chars().filter(|c| c.is_ascii_alphanumeric() || ".-_".contains(*c)).take(60).collect::<String>();
    let Some(mut d) = plist::parse_any(body) else { return "unreadable".into() };
    let mut n = d.get_string("Request").map_or("unnamed".into(), short);
    if n == "SetValue" {
        n = format!("SetValue {}", d.get_string("Key").map_or("without a key".into(), short));
    }
    lockdown::wipe_node(&mut d);
    n
}

/// One client's connection to lockdownd.
pub(super) struct Watch {
    requests: Requests,
    names: Vec<String>,
    client: Option<SocketAddr>,
    who: Option<(u32, String)>,
    over: bool,
}

impl Watch {
    pub fn new(s: &TcpStream) -> Watch {
        Watch { requests: Requests::default(), names: Vec::new(), client: s.peer_addr().ok(), who: None, over: false }
    }

    /// False: there is nothing more to see.
    pub fn feed(&mut self, b: &[u8]) -> bool {
        for s in self.requests.feed(b) {
            match s {
                Seen::Ask(n) => {
                    if n == "Pair" || n.starts_with("SetValue") {
                        let who = self.who();
                        tracing::warn!("lockdown: {who} sends {n}{}", if n == "Pair" { ", which puts the Trust question on the phone" } else { "" });
                    }
                    // Pair is sent again every second until it is answered
                    if self.names.last() != Some(&n) && self.names.len() < 20 {
                        self.names.push(n);
                    }
                }
                Seen::End(how) => {
                    self.end(how);
                    return false;
                }
            }
        }
        true
    }

    fn who(&mut self) -> String {
        let client = self.client;
        let (pid, name) = self.who.get_or_insert_with(|| {
            let pid = client.map_or(0, |c| pid_of(c.port(), None));
            (pid, if pid == 0 { "a program that is gone".into() } else { super::process_name(pid) })
        });
        if *pid == std::process::id() { format!("{name} (this program)") } else { format!("{name} (pid {pid})") }
    }

    fn end(&mut self, how: &str) {
        if std::mem::replace(&mut self.over, true) || self.names.is_empty() {
            return;
        }
        let line = format!("{}: {}, {how}", self.who(), self.names.join(", "));
        // the observer asks the same few things all the time
        static LAST: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        last.retain(|l| l.1.elapsed() < Duration::from_secs(60));
        if !last.iter().any(|l| l.0 == line) {
            tracing::info!("lockdown: {line}");
            last.push((line, Instant::now()));
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.end("then it hung up");
    }
}

/// Who a process runs as: the `TOKEN_USER` of its token, in storage that keeps it aligned. None: Windows doesn't tell, as
/// for the processes of other accounts.
fn user_of(pid: u32) -> Option<Vec<u64>> {
    // SAFETY: both handles are closed here, and the buffer is larger than a user with the longest SID takes.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut token = HANDLE::default();
        let mut user = vec![0u64; 32];
        let mut len = 0;
        let read = OpenProcessToken(process, TOKEN_QUERY, &mut token).and_then(|()| GetTokenInformation(token, TokenUser, Some(user.as_mut_ptr().cast()), 256, &mut len));
        let _ = CloseHandle(token);
        let _ = CloseHandle(process);
        read.ok().map(|()| user)
    }
}

/// Whether the program at the other end of this connection runs as the user that we run as, in whatever
/// session. The port is open to every account of the PC, and one that can't be told is not served.
pub(super) fn same_account(c: &TcpStream) -> bool {
    let (Ok(from), Ok(to)) = (c.peer_addr(), c.local_addr()) else { return false };
    let sid = |u: &[u64]| {
        // SAFETY: `u` holds a TOKEN_USER, whose SID lies in it too.
        unsafe { (*(u.as_ptr() as *const TOKEN_USER)).User.Sid }
    };
    let pid = pid_of(from.port(), Some(to.port()));
    let (Some(theirs), Some(ours)) = ((pid != 0).then(|| user_of(pid)).flatten(), user_of(std::process::id())) else { return false };
    // SAFETY: two SIDs in buffers that live through the call.
    unsafe { EqualSid(sid(&theirs), sid(&ours)).is_ok() }
}

/// The process at the other end of a loopback connection to us, by its port.
fn pid_of(port: u16, to: Option<u16>) -> u32 {
    // SAFETY: the buffer is as large as Windows asked for, with room to spare, and only the rows it reports are read.
    unsafe {
        let mut size = 0u32;
        let _ = GetExtendedTcpTable(None, &mut size, false, AF_INET.0 as u32, TCP_TABLE_OWNER_PID_ALL, 0);
        let mut buf = vec![0u64; (size as usize + 8192) / 8];
        size = (buf.len() * 8) as u32;
        if GetExtendedTcpTable(Some(buf.as_mut_ptr() as _), &mut size, false, AF_INET.0 as u32, TCP_TABLE_OWNER_PID_ALL, 0) != 0 {
            return 0;
        }
        let t = &*(buf.as_ptr() as *const MIB_TCPTABLE_OWNER_PID);
        let rows = std::slice::from_raw_parts(t.table.as_ptr(), t.dwNumEntries as usize);
        let here = u32::from_ne_bytes([127, 0, 0, 1]);
        rows.iter().find(|r| u16::from_be(r.dwLocalPort as u16) == port && r.dwLocalAddr == here && r.dwRemoteAddr == here && to.is_none_or(|t| u16::from_be(r.dwRemotePort as u16) == t)).map_or(0, |r| r.dwOwningPid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(kv: &[(&str, &str)], binary: bool) -> Vec<u8> {
        let d: ::plist::Dictionary = kv.iter().map(|(k, v)| (k.to_string(), ::plist::Value::from(*v))).collect();
        let mut b = vec![0; 4];
        let v = ::plist::Value::Dictionary(d);
        if binary { v.to_writer_binary(&mut b) } else { v.to_writer_xml(&mut b) }.unwrap();
        let n = (b.len() - 4) as u32;
        b[..4].copy_from_slice(&n.to_be_bytes());
        b
    }

    #[test]
    fn only_a_program_of_this_user_is_served() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let c = std::net::TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let (s, _) = l.accept().unwrap();
        assert!(same_account(&s), "a program of this user, this one");
        assert!(user_of(4).is_none(), "Windows' own processes are another account's");
        assert_eq!(pid_of(c.local_addr().unwrap().port(), Some(1)), 0, "another connection from the same port is not this one");
    }

    fn ask(s: &str) -> Seen {
        Seen::Ask(s.into())
    }

    #[test]
    fn names_only_and_nothing_of_tls() {
        for binary in [false, true] {
            let mut all = frame(&[("Request", "GetValue"), ("Key", "SECRET-KEY")], binary);
            all.extend(frame(&[("Request", "SetValue"), ("Key", "UntrustedHostBUID"), ("Value", "SECRET")], binary));
            all.extend(frame(&[("Request", "Pair"), ("PairRecord", "SECRET")], binary));
            all.extend(frame(&[("Request", "StartSession"), ("HostID", "SECRET")], binary));
            all.extend([0x16, 3, 1, 0, 4, 1, 2, 3, 4]);
            let want = [ask("GetValue"), ask("SetValue UntrustedHostBUID"), ask("Pair"), ask("StartSession"), Seen::End("then TLS")];
            assert_eq!(Requests::default().feed(&all), want);
            // in any pieces
            for size in [1, 3, 7, 1000] {
                let mut r = Requests::default();
                let got: Vec<Seen> = all[..all.len() - 8].chunks(size).flat_map(|c| r.feed(c)).collect();
                assert_eq!(got, want, "{size}");
            }
        }
    }

    #[test]
    fn whatever_else_a_client_sends() {
        assert_eq!(Requests::default().feed(&[0; 9]), [Seen::End("then something else")]);
        assert_eq!(Requests::default().feed(&[0xff; 9]), [Seen::End("then something else")]);
        assert_eq!(Requests::default().feed(b"\0\0\0\x03abc"), [ask("unreadable")]);
        assert_eq!(name(&frame(&[("Request", "a b\nSECRET<>")], false)[4..]), "abSECRET");
        let mut x = 7u32;
        let good = frame(&[("Request", "Pair")], true);
        for _ in 0..5000 {
            let mut b = good.clone();
            for _ in 0..4 {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let i = (x >> 8) as usize % b.len();
                b[i] = x as u8;
            }
            Requests::default().feed(&b);
        }
    }

    /// Port 27016 answers every program of this PC, and some hundred bytes can stand for gigabytes. Here for 260,000 lists,
    /// which would do no harm.
    #[test]
    fn a_small_request_that_unfolds_is_not_read() {
        let send = |body: Vec<u8>| {
            let mut all = (body.len() as u32).to_be_bytes().to_vec();
            all.extend(body);
            Requests::default().feed(&all)
        };
        assert_eq!(send(winbase::bplist::shared(10)), [ask("unnamed")], "a list that is only a little larger than it looks");
        assert!(winbase::bplist::shared(18).len() < 300);
        assert_eq!(send(winbase::bplist::shared(18)), [ask("unreadable")]);
        assert_eq!(send(winbase::bplist::nested(17_500)), [ask("unreadable")]);
    }

    #[test]
    fn the_client_is_found() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let _c = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let (s, _) = l.accept().unwrap();
        let mut w = Watch::new(&s);
        assert!(w.who().ends_with("(this program)"));
    }
}
