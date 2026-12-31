//! The real exe as somebody at a terminal and as a program uses it: `iphone-mcp do` with files and pipes, and
//! `iphone-mcp shell` in a console that this test reads and types into.

#[path = "../../observer/tests/common/mod.rs"]
mod common;

use std::ffi::c_void;
use std::io::{Read, Write};
use std::os::windows::io::FromRawHandle;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{Rig, quick, rig_with};
use pipe::{Answer, Client, News, Server, Service, Status};
use proto::approve::{Act, Place, Question, Settled};
use proto::wire::{Asks, Call};
use proto::*;
use serde_json::Value;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Console::*;
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Threading::*;
use windows::core::PWSTR;

const EXE: &str = env!("CARGO_BIN_EXE_iphone-mcp");

/// The simulated iPhone, and a tap on "Send" that asks first.
struct Asking {
    obs: Arc<dyn Service>,
    answers: Mutex<Vec<(bool, Place)>>,
    sent: AtomicU32,
}

impl Service for Asking {
    fn call(&self, c: &Client, call: Call, p: &dyn Fn(f64, f64, String), stop: &dyn Fn() -> bool) -> Result<Answer> {
        self.obs.call(c, call, p, stop)
    }
    fn call_asking(&self, c: &Client, call: Call, asks: Asks, show: &dyn Fn(News), p: &dyn Fn(f64, f64, String), stop: &dyn Fn() -> bool) -> Result<Answer> {
        let sends = matches!(&call, Call::Batch(b) if b.actions.iter().any(|a| matches!(&a.what, Do::Tap { target, .. } if target.text.as_deref() == Some("Send"))));
        if !sends {
            return self.obs.call(c, call, p, stop);
        }
        if asks != Asks::Now {
            return Err(Error::new(Code::NeedsApproval, "Tap 'Send' needs the user's yes"));
        }
        let q = Question { id: 27, act: Act::Send, what: "Tap 'Send'".into(), to: Some("Anna".into()), text: Some("see you at 8".into()), app: Some("Messages".into()), phone: "SIM".into(), reason: None, client: c.name.clone(), asked: 0, until: u64::MAX };
        show(News::Ask(q));
        let before = self.answers.lock().unwrap().len();
        loop {
            if stop() {
                return Err(Error::new(Code::Cancelled, "Cancelled"));
            }
            if let Some((yes, by)) = self.answers.lock().unwrap().get(before).copied() {
                show(News::Settled { id: 27, how: if yes { Settled::Yes } else { Settled::No }, by: Some(by) });
                if !yes {
                    return Err(Error::new(Code::Declined, "The user said no, and nothing was sent"));
                }
                self.sent.fetch_add(1, SeqCst);
                return Answer::json(&BatchResult { ok: true, completed: 1, ..BatchResult::default() });
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn answer(&self, _: &Client, _: u64, yes: bool, place: Place) -> std::result::Result<Settled, String> {
        self.answers.lock().unwrap().push((yes, place));
        Ok(if yes { Settled::Yes } else { Settled::No })
    }
    fn client_gone(&self, c: &Client) {
        self.obs.client_gone(c);
    }
    fn retire(&self) {
        self.obs.retire();
    }
    fn paused(&self, on: bool) {
        self.obs.paused(on);
    }
    fn status(&self) -> Status {
        self.obs.status()
    }
}

struct Desk {
    copy: String,
    rig: Rig,
    asking: Arc<Asking>,
    _server: Server,
}

fn desk() -> Desk {
    let copy = pipe::win::random_token();
    let rig = rig_with(testkit::Config::default(), quick());
    // never older than the exe, which would replace it
    let server = Server::open(&format!("{}.{copy}", pipe::observer_pipe().unwrap()), u64::MAX, || ()).unwrap();
    let asking = Arc::new(Asking { obs: rig.obs.clone(), answers: Mutex::default(), sent: AtomicU32::new(0) });
    server.set_service(asking.clone());
    Desk { copy, rig, asking, _server: server }
}

impl Desk {
    fn history(&self) -> std::path::PathBuf {
        winbase::setup::sys::local_app_data().unwrap().join("iphone-mcp").join(format!("shell-history-{}.txt", self.copy))
    }

    fn run(&self, args: &[&str], input: Option<&[u8]>) -> Output {
        let mut c = Command::new(EXE).env("IPHONE_MCP_INSTANCE", &self.copy).args(args).stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        if let Some(b) = input {
            c.stdin.take().unwrap().write_all(b).unwrap();
        }
        c.wait_with_output().unwrap()
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.history());
    }
}

fn out(o: &Output) -> String {
    String::from_utf8(o.stdout.clone()).unwrap() + &String::from_utf8_lossy(&o.stderr)
}

fn ends(o: &Output, code: i32) {
    assert_eq!(o.status.code(), Some(code), "{}", out(o));
}

#[test]
fn commands_from_arguments_a_file_and_a_pipe() {
    let d = desk();
    let o = d.run(&["do", "open Settings; tap 'Wi-Fi'"], None);
    ends(&o, 0);
    assert!(out(&o).contains("open Settings\nok"), "{}", out(&o));
    assert_eq!(d.rig.stack().last(), Some(&"Wi-Fi"));
    // `exit` ends it there, and not what stands before it
    ends(&d.run(&["do", "open Settings fresh=no; home; exit; open Notes"], None), 0);
    assert_eq!(d.rig.sim.ui(|u| u.place.clone()), testkit::Place::Home);
    // PowerShell takes the inner quotes away and splits
    ends(&d.run(&["do", "open", "Input", "Probe"], None), 0);
    let f = std::env::temp_dir().join(format!("steps {}.txt", d.copy));
    std::fs::write(&f, "\u{feff}# Grüße\r\nopen Settings\r\ntap \"General\"\r\n").unwrap();
    ends(&d.run(&["do", "--file", f.to_str().unwrap()], None), 0);
    std::fs::remove_file(&f).unwrap();
    assert_eq!(d.rig.stack().last(), Some(&"General"));
    let o = d.run(&["do"], Some(b"open_app(\"Settings\")\nscreen()\n"));
    ends(&o, 0);
    assert!(out(&o).contains("General") && !out(&o).contains('\x1b'), "{}", out(&o));
    assert!(!d.history().exists(), "`do` has no history");
}

#[test]
fn it_ends_with_a_number_that_says_why() {
    let d = desk();
    let code = |line: &str, code: i32| {
        let o = d.run(&["do", line], None);
        ends(&o, code);
        out(&o)
    };
    assert!(code("open Settings; tapp x", 2).contains("Did you mean tap"));
    assert!(code("", 2).contains("nothing to do"));
    ends(&d.run(&["do"], Some(b"")), 2);
    assert!(out(&d.run(&["do"], Some(b"type Gr\xfc\xdfe"))).contains("UTF-8"));
    assert_eq!(d.rig.sim.inputs(), 0);
    code("open Settings; tap \"Not there\"; home", 1);
    assert!(code("restart", 5).contains("terminal window of your own"));
    assert!(code("restart confirm=yes", 5).contains("terminal"));
    assert!(code("tap Send", 5).contains("needs"));
    assert_eq!(d.asking.sent.load(SeqCst), 0);
    d.rig.obs.paused(true);
    assert!(code("home", 4).contains("iphone-mcp resume"));
    d.rig.obs.paused(false);
    d.rig.sim.ui(|u| u.lock());
    assert!(code("home", 3).contains("locked"));
}

#[test]
fn json_has_a_line_for_each_command() {
    let d = desk();
    let o = d.run(&["do", "--json", "open Settings; apps match=bank; tap Nowhere; home"], None);
    ends(&o, 1);
    let v: Vec<Value> = String::from_utf8(o.stdout).unwrap().lines().map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l}"))).collect();
    assert_eq!(v.iter().map(|v| (v["step"].as_u64().unwrap(), v["command"].as_str().unwrap(), v["ok"].as_bool().unwrap())).collect::<Vec<_>>(), [(1, "open_app", true), (2, "apps", true), (3, "tap", false)]);
    assert_eq!((&v[1]["result"]["apps"][0]["name"], &v[2]["error"]["code"], &v[2]["sent"]), (&"Bank".into(), &"target_not_found".into(), &false.into()));
}

/// Turned off by the user: this starts it no more than an agent does.
#[test]
fn it_starts_nothing_against_the_users_stop() {
    let copy = pipe::win::random_token();
    let run = |a: &[&str]| Command::new(EXE).env("IPHONE_MCP_INSTANCE", &copy).env("IPHONE_MCP_IDLE_MINUTES", "0.02").env("IPHONE_MCP_TEST_LIFTS", "1").args(a).stdin(Stdio::null()).output().unwrap();
    ends(&run(&["stop"]), 0);
    let o = run(&["do", "home"]);
    ends(&o, 4);
    assert!(out(&o).contains("turned off") && out(&o).contains("iphone-mcp start"), "{}", out(&o));
    // clears the note, which only a person or a test may, and ends by itself
    ends(&run(&["start"]), 0);
    assert_eq!(run(&["shell"]).status.code(), Some(2), "a shell without a terminal");
}

// a console of our own

/// A pseudo console with the shell in it, and the text on its screen.
struct Terminal {
    console: HPCON,
    process: PROCESS_INFORMATION,
    to: std::fs::File,
    screen: Arc<Mutex<Screen>>,
}

const COLUMNS: usize = 100;
/// So many that nothing scrolls away, which `Screen` doesn't know.
const ROWS: i16 = 300;

/// Enough of a terminal for what the console host sends.
#[derive(Default)]
struct Screen {
    rows: Vec<Vec<char>>,
    at: (usize, usize),
    left: String,
}

impl Screen {
    fn feed(&mut self, s: &str) {
        let all = std::mem::take(&mut self.left) + s;
        let mut c = all.chars().peekable();
        while let Some(x) = c.next() {
            match x {
                '\x1b' => {
                    let rest: String = c.clone().collect();
                    let end = match rest.chars().next() {
                        Some('[') => rest[1..].find(|c: char| ('@'..='~').contains(&c)).map(|n| n + 2),
                        Some(']') => rest.find('\x07').map(|n| n + 1).or(rest.find("\x1b\\").map(|n| n + 2)),
                        Some(_) => Some(1),
                        None => None,
                    };
                    let Some(end) = end else {
                        self.left = format!("\x1b{rest}");
                        return;
                    };
                    if rest.starts_with('[') {
                        self.command(&rest[1..end]);
                    }
                    for _ in 0..end {
                        c.next();
                    }
                }
                '\r' => self.at.1 = 0,
                '\n' => self.at.0 += 1,
                '\x08' => self.at.1 = self.at.1.saturating_sub(1),
                x if x.is_control() => {}
                x => {
                    let (r, k) = self.at;
                    self.row(r);
                    while self.rows[r].len() <= k {
                        self.rows[r].push(' ');
                    }
                    self.rows[r][k] = x;
                    self.at.1 += 1;
                }
            }
        }
    }

    fn row(&mut self, r: usize) {
        while self.rows.len() <= r {
            self.rows.push(Vec::new());
        }
    }

    fn command(&mut self, s: &str) {
        let (args, name) = s.split_at(s.len() - 1);
        let n: Vec<usize> = args.trim_start_matches('?').split(';').map(|a| a.parse().unwrap_or(0)).collect();
        let one = n[0].max(1);
        match name {
            "H" => self.at = (one - 1, n.get(1).copied().unwrap_or(1).max(1) - 1),
            "A" => self.at.0 = self.at.0.saturating_sub(one),
            "B" => self.at.0 += one,
            "C" => self.at.1 += one,
            "D" => self.at.1 = self.at.1.saturating_sub(one),
            "K" => {
                self.row(self.at.0);
                self.rows[self.at.0].truncate(self.at.1);
            }
            "X" => {
                self.row(self.at.0);
                let (r, k) = self.at;
                self.rows[r].iter_mut().skip(k).take(one).for_each(|c| *c = ' ');
            }
            "J" if n[0] == 2 => self.rows.clear(),
            "J" => {
                self.row(self.at.0);
                self.rows[self.at.0].truncate(self.at.1);
                self.rows.truncate(self.at.0 + 1);
            }
            _ => {}
        }
    }

    fn text(&self) -> String {
        self.rows.iter().map(|r| r.iter().collect::<String>().trim_end().to_string()).collect::<Vec<_>>().join("\n").trim_end().to_string()
    }
}

impl Terminal {
    fn start(d: &Desk) -> Terminal {
        Terminal::started(d, false)
    }

    /// `deaf`: by a program that ignores Ctrl+C, as those that run other programs often do. Windows hands that on.
    fn started(d: &Desk, deaf: bool) -> Terminal {
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let mut line: Vec<u16> = format!("\"{EXE}\" shell\0").encode_utf16().collect();
        let mut env: Vec<u16> = Vec::new();
        for (k, v) in std::env::vars().filter(|(k, _)| k != "NO_COLOR" && k != "IPHONE_MCP_INSTANCE").chain([("IPHONE_MCP_INSTANCE".into(), d.copy.clone())]) {
            env.extend(format!("{k}={v}\0").encode_utf16());
        }
        env.push(0);
        // SAFETY: handles from the calls before, buffers that outlive them, and an attribute list of the size that was asked for.
        unsafe {
            let (mut in_r, mut in_w, mut out_r, mut out_w) = (HANDLE::default(), HANDLE::default(), HANDLE::default(), HANDLE::default());
            CreatePipe(&mut in_r, &mut in_w, None, 0).unwrap();
            CreatePipe(&mut out_r, &mut out_w, None, 0).unwrap();
            let console = CreatePseudoConsole(COORD { X: COLUMNS as i16, Y: ROWS }, in_r, out_w, 0).unwrap();
            let _ = (CloseHandle(in_r), CloseHandle(out_w));
            let mut size = 0;
            let _ = InitializeProcThreadAttributeList(None, 1, None, &mut size);
            let mut room = vec![0usize; size.div_ceil(8)];
            let list = LPPROC_THREAD_ATTRIBUTE_LIST(room.as_mut_ptr().cast());
            InitializeProcThreadAttributeList(Some(list), 1, None, &mut size).unwrap();
            UpdateProcThreadAttribute(list, 0, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize, Some(console.0 as *const c_void), size_of::<HPCON>(), None, None).unwrap();
            let mut si = STARTUPINFOEXW::default();
            si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            // or it would get the ones of the test runner
            si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            si.lpAttributeList = list;
            let mut process = PROCESS_INFORMATION::default();
            SetConsoleCtrlHandler(None, deaf).unwrap();
            let flags = EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT;
            CreateProcessW(None, Some(PWSTR(line.as_mut_ptr())), None, None, false, flags, Some(env.as_ptr().cast()), None, (&raw const si).cast(), &mut process).unwrap();
            SetConsoleCtrlHandler(None, false).unwrap();
            DeleteProcThreadAttributeList(list);
            let screen = Arc::new(Mutex::new(Screen::default()));
            let (s, mut from) = (screen.clone(), std::fs::File::from_raw_handle(out_r.0));
            std::thread::spawn(move || {
                let (mut b, mut whole) = ([0u8; 4096], Vec::new());
                while let Ok(n) = from.read(&mut b) {
                    if n == 0 {
                        return;
                    }
                    whole.extend(&b[..n]);
                    let good = std::str::from_utf8(&whole).map_or_else(|e| e.valid_up_to(), str::len);
                    let t = String::from_utf8(whole.drain(..good).collect()).unwrap();
                    s.lock().unwrap().feed(&t);
                }
            });
            Terminal { console, process, to: std::fs::File::from_raw_handle(in_w.0), screen }
        }
    }

    fn keys(&mut self, s: &str) {
        self.to.write_all(s.as_bytes()).unwrap();
        self.to.flush().unwrap();
    }

    fn text(&self) -> String {
        self.screen.lock().unwrap().text()
    }

    #[track_caller]
    fn until(&self, what: &str, f: impl Fn(&str) -> bool) {
        let end = Instant::now() + Duration::from_secs(40);
        while !f(&self.text()) {
            assert!(Instant::now() < end, "{what}:\n{}", self.text());
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The row with the cursor's prompt.
    fn last(t: &str) -> String {
        t.lines().rev().find(|l| l.starts_with("iphone>")).unwrap_or_default().to_string()
    }

    /// As with a click on the window's cross.
    fn close(&mut self) {
        // SAFETY: once, as `drop` leaves out one that is gone.
        unsafe { ClosePseudoConsole(std::mem::take(&mut self.console)) };
    }

    fn wait_end(&self) -> Option<u32> {
        // SAFETY: a process we started.
        unsafe {
            WaitForSingleObject(self.process.hProcess, 20_000);
            let mut c = 0;
            GetExitCodeProcess(self.process.hProcess, &mut c).ok().map(|()| c)
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // SAFETY: each of them once.
        unsafe {
            let _ = TerminateProcess(self.process.hProcess, 1);
            if !self.console.is_invalid() {
                ClosePseudoConsole(self.console);
            }
            let _ = (CloseHandle(self.process.hProcess), CloseHandle(self.process.hThread));
        }
    }
}

const PROMPT: &str = "\niphone>";

#[test]
fn a_person_at_the_prompt() {
    let d = desk();
    let mut t = Terminal::start(&d);
    t.until("the prompt", |s| s.contains(PROMPT));
    // the phone's apps are proposed while the name is typed, and the hint stands behind it
    t.keys("open sett");
    t.until("a proposal", |s| s.contains("open settings") && s.lines().any(|l| l.trim_start().starts_with("Settings")));
    t.keys("\t");
    t.until("Tab takes it", |s| Terminal::last(s).starts_with("iphone> open Settings"));
    t.keys("\r");
    t.until("the answer", |s| s.contains("\nok ") && s.trim_end().ends_with("iphone>"));
    assert_eq!(d.rig.sim.ui(|u| u.place.clone()), testkit::Place::App("Settings".into()));
    // labels of the screen that is there now
    t.keys("tap blue");
    t.until("a label", |s| s.lines().any(|l| l.trim_start().starts_with("Bluetooth") && l.contains("on the screen")));
    t.keys("\x1b");
    // a mistake is explained under the line, and nothing is sent
    let before = d.rig.sim.inputs();
    t.until("Escape", |s| Terminal::last(s).trim_end() == "iphone>");
    t.keys("tapp Wi-Fi\r");
    t.until("the mistake", |s| s.contains("^^^^") && s.contains("Did you mean tap"));
    assert_eq!(d.rig.sim.inputs(), before);
    // letters of other languages arrive whole
    t.keys("type Grüße 😀");
    t.until("umlauts", |s| Terminal::last(s).contains("Grüße"));
    t.keys("\x03");
    t.until("the line is dropped", |s| Terminal::last(s).trim_end() == "iphone>");
    t.keys("help tap\r");
    // its proposal had the usage already
    t.until("help", |s| s.contains("fields: ") && s.trim_end().ends_with("iphone>"));
    t.keys("\x04");
    assert_eq!(t.wait_end(), Some(0));
    let kept = std::fs::read_to_string(d.history()).unwrap_or_default();
    assert_eq!(kept, "open Settings\n", "only what holds nothing private");
}

/// On a busy PC, or with quick hands, the next key is there before the line has begun to run.
#[test]
fn a_key_right_behind_enter_is_not_lost() {
    let d = desk();
    let mut t = Terminal::start(&d);
    t.until("the prompt", |s| s.contains(PROMPT));
    t.keys("open Settings\r");
    t.until("the answer", |s| s.contains("\nok "));
    for n in 1..=5 {
        let at = Instant::now();
        t.keys("press General; wait 9s; release\r\x03");
        t.until("it stops", |s| s.matches("Stopped").count() == n && s.trim_end().ends_with("iphone>"));
        assert!(at.elapsed() < Duration::from_secs(5), "{:?}", at.elapsed());
        assert!(!d.rig.sim.held());
    }
    t.keys("help tap\r\x04");
    assert_eq!(t.wait_end(), Some(0));
}

#[test]
fn ctrl_c_at_the_prompt_stops_the_phone_and_not_the_shell() {
    ctrl_c(false);
}

#[test]
fn ctrl_c_is_heard_whoever_started_the_shell() {
    ctrl_c(true);
}

fn ctrl_c(deaf: bool) {
    let d = desk();
    let mut t = Terminal::started(&d, deaf);
    t.until("the prompt", |s| s.contains(PROMPT));
    t.keys("open Settings\r");
    t.until("the answer", |s| s.contains("\nok "));
    t.keys("press General; wait 9s; release\r");
    let end = Instant::now() + Duration::from_secs(40);
    while !d.rig.sim.held() {
        assert!(Instant::now() < end, "{}", t.text());
        std::thread::sleep(Duration::from_millis(2));
    }
    t.keys("\x03");
    let at = Instant::now();
    assert!(common::eventually(|| !d.rig.sim.held()));
    println!("up after {:?}", at.elapsed());
    assert!(at.elapsed() < Duration::from_secs(2), "{:?}", at.elapsed());
    t.until("it says so", |s| s.contains("Stopped") && s.trim_end().ends_with("iphone>"));
    t.keys("home\r");
    t.until("it goes on", |s| s.matches("\nok ").count() == 2);
    t.keys("exit\r");
    assert_eq!(t.wait_end(), Some(0));
}

#[test]
fn a_window_that_is_closed_lets_go() {
    let d = desk();
    let mut t = Terminal::start(&d);
    t.until("the prompt", |s| s.contains(PROMPT));
    t.keys("open Settings\r");
    t.until("the answer", |s| s.contains("\nok "));
    t.keys("press General; wait 9s; release\r");
    let end = Instant::now() + Duration::from_secs(40);
    while !d.rig.sim.held() {
        assert!(Instant::now() < end, "{}", t.text());
        std::thread::sleep(Duration::from_millis(2));
    }
    let at = Instant::now();
    t.close();
    assert!(common::eventually(|| !d.rig.sim.held()));
    println!("up after {:?}", at.elapsed());
    assert!(at.elapsed() < Duration::from_secs(3), "{:?}", at.elapsed());
    assert!(common::eventually(|| d.rig.obs.status().phones.iter().all(|p| p.controlled_by.is_none())), "nobody has the phone");
}

#[test]
fn a_question_is_answered_where_it_is_typed() {
    let d = desk();
    let mut t = Terminal::start(&d);
    t.until("the prompt", |s| s.contains(PROMPT));
    // a no, a typo and Enter alone are all a no; only a yes sends
    for (n, (keys, sent)) in [("n\r", 0), ("home\r", 0), ("\r", 0), ("yes\r", 1)].into_iter().enumerate() {
        t.keys("tap Send\r");
        t.until("the question", |s| s.matches("Do it?").count() == n + 1 && s.contains("Tap 'Send'") && s.contains("Anna") && s.contains("see you at 8"));
        std::thread::sleep(Duration::from_millis(700));
        t.keys(keys);
        assert!(common::eventually(|| d.asking.answers.lock().unwrap().len() == n + 1));
        assert_eq!(d.asking.answers.lock().unwrap()[n], (sent == 1, Place::Client), "{keys:?}");
        t.until("the prompt again", |s| s.trim_end().ends_with("iphone>"));
        assert_eq!(d.asking.sent.load(SeqCst), sent);
    }
    // what needs a yes and has no question of its own is asked here
    t.keys("restart\r");
    t.until("the question", |s| s.matches("Do it?").count() == 5);
    std::thread::sleep(Duration::from_millis(700));
    t.keys("n\r");
    t.until("the prompt again", |s| s.trim_end().ends_with("iphone>"));
    assert!(d.rig.sim.calls().iter().all(|c| c != "reboot"));
}
