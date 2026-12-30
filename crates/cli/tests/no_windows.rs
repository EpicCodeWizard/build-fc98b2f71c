//! The program shows nothing on this PC: no window, dialog, tray icon or notice. Everything is told through the agent, or in
//! the terminal where somebody typed a command.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const EXE: &str = env!("CARGO_BIN_EXE_iphone-mcp");

/// What shows something, by the start of its name. Also what opens another program's window.
const SHOWS: &[&str] = &[
    "CreateWindow", "CreateDialog", "DialogBox", "MessageBox", "SoftModalMessageBox", "ShellMessageBox", "TaskDialog", "Shell_NotifyIcon", "ShowWindow",
    "AnimateWindow", "SetForegroundWindow", "FlashWindow", "TrackPopupMenu", "CreatePopupMenu", "AllocConsole", "AttachConsole", "ShellExecute", "SHOpenFolder",
    "SHBrowseForFolder", "GetOpenFileName", "GetSaveFileName", "PropertySheet", "WinHelp", "HtmlHelp", "WTSSendMessage", "CredUI",
];

/// Name, the only file that may use it, and why.
const ALLOWED: &[(&str, &str, &str)] = &[
    ("CreateWindowExW", "cli/src/session.rs", "hears that the user signs out; never shown, which `what_it_really_opens` looks at"),
    ("ShellExecuteExW", "winbase/src/elevate.rs", "Windows' administrator prompt, the only way to ask for it"),
    ("ShellExecuteW", "cli/src/view.rs", "the live page in the user's own browser, only for the command `view`, which the user allowed"),
];

fn u16_at(b: &[u8], i: usize) -> usize {
    u16::from_le_bytes([b[i], b[i + 1]]) as usize
}

fn u32_at(b: &[u8], i: usize) -> usize {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) as usize
}

fn text_at(b: &[u8], i: usize) -> String {
    let n = b[i..].iter().position(|c| *c == 0).unwrap();
    String::from_utf8_lossy(&b[i..i + n]).into_owned()
}

/// Every function that a 64-bit exe imports, at its start or later: (dll, name).
fn imports(b: &[u8]) -> Vec<(String, String)> {
    let pe = u32_at(b, 0x3c);
    let (count, head) = (u16_at(b, pe + 6), pe + 24);
    let sections = head + u16_at(b, pe + 20);
    assert_eq!(u16_at(b, head), 0x20b, "a 64-bit exe");
    let at = |rva: usize| {
        (0..count).map(|i| sections + 40 * i).find_map(|s| {
            let (start, size) = (u32_at(b, s + 12), u32_at(b, s + 8).max(u32_at(b, s + 16)));
            (start..start + size).contains(&rva).then(|| rva - start + u32_at(b, s + 20))
        })
    };
    let mut v = Vec::new();
    // directory, size of an entry, where in it the dll's name and the list of functions are
    for (dir, size, name, list) in [(1, 20, 12, 0), (13, 32, 4, 16)] {
        let rva = u32_at(b, head + 112 + 8 * dir);
        let Some(mut e) = (rva != 0).then(|| at(rva).unwrap()) else { continue };
        while u32_at(b, e + name) != 0 {
            let dll = text_at(b, at(u32_at(b, e + name)).unwrap()).to_ascii_lowercase();
            let first = if dir == 1 && u32_at(b, e + list) == 0 { u32_at(b, e + 16) } else { u32_at(b, e + list) };
            let mut t = at(first).unwrap();
            while b[t..t + 8] != [0; 8] {
                let f = if b[t + 7] & 0x80 != 0 { format!("#{}", u16_at(b, t)) } else { text_at(b, at(u32_at(b, t)).unwrap() + 2) };
                v.push((dll.clone(), f));
                t += 8;
            }
            e += size;
        }
    }
    v
}

fn shows(f: &str) -> bool {
    SHOWS.iter().any(|s| f.starts_with(s))
}

#[test]
fn the_exe_calls_nothing_that_shows_something() {
    let b = std::fs::read(EXE).unwrap();
    let all = imports(&b);
    // the list is read at all, at the start and later
    assert!(all.len() > 200 && all.iter().any(|(_, f)| f == "CreateFileW") && all.iter().any(|(d, _)| d == "user32.dll"), "{}", all.len());
    let bad: Vec<_> = all.iter().filter(|(d, f)| shows(f) && !ALLOWED.iter().any(|a| a.0 == f) || ["comctl32.dll", "comdlg32.dll", "credui.dll"].contains(&d.as_str())).collect();
    assert!(bad.is_empty(), "{bad:?}");
    // nor by a name it looks up while it runs
    let has = |t: &[u8]| b.windows(t.len()).any(|w| w == t);
    for name in ["Shell_NotifyIconW", "MessageBoxW", "MessageBoxA", "TaskDialogIndirect", "DialogBoxIndirectParamW", "CreateDialogIndirectParamW", "ToastNotificationManager"] {
        let wide: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert!(!has(name.as_bytes()) && !has(&wide), "{name}");
    }
    for (name, ..) in ALLOWED {
        assert!(all.iter().any(|(_, f)| f == name), "{name} is not used any more: take it off the list");
    }
}

fn sources(d: &Path, v: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(d).unwrap().flatten().map(|e| e.path()) {
        if e.is_dir() {
            if !e.ends_with("third_party") && !e.ends_with("tests") && !e.ends_with("examples") {
                sources(&e, v);
            }
        } else if e.extension().is_some_and(|x| x == "rs") {
            v.push(e);
        }
    }
}

/// The exe can't tell who calls a function that is allowed for one file.
#[test]
fn each_exception_is_used_in_its_one_file() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf();
    let mut v = Vec::new();
    sources(&crates, &mut v);
    assert!(v.len() > 100);
    for f in v {
        let text = std::fs::read_to_string(&f).unwrap();
        let name = f.strip_prefix(&crates).unwrap().to_string_lossy().replace('\\', "/");
        for (i, l) in text.lines().enumerate().filter(|(_, l)| !l.trim_start().starts_with("//")) {
            for word in l.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|w| shows(w)) {
                assert!(ALLOWED.iter().any(|a| a.0 == word && a.1 == name), "{name}:{}: {word}", i + 1);
            }
        }
    }
}

/// The background process of a test copy, which has no phone: its windows, by class, and whether they show.
#[test]
fn what_it_really_opens() {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible};
    use windows::core::BOOL;

    let copy = pipe::win::random_token();
    let run = |a: &str| Command::new(EXE).env("IPHONE_MCP_INSTANCE", &copy).env("IPHONE_MCP_IDLE_MINUTES", "0.05").arg(a).stdin(Stdio::null()).stdout(Stdio::null()).status().unwrap();
    assert!(run("start").success());
    let end = Instant::now() + Duration::from_secs(10);
    let hello = pipe::Hello { client: "test".into(), build: 0 };
    let o = loop {
        match pipe::Connection::open(&format!("{}.{copy}", pipe::observer_pipe().unwrap()), &hello) {
            Ok(o) => break o,
            Err(_) => assert!(Instant::now() < end, "no observer"),
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    unsafe extern "system" fn one(h: HWND, p: LPARAM) -> BOOL {
        // SAFETY: `p` is the list below, which outlives the enumeration; the buffer has its own length.
        unsafe {
            let (pid, v) = &mut *(p.0 as *mut (u32, Vec<(String, bool)>));
            let mut of = 0;
            GetWindowThreadProcessId(h, Some(&mut of));
            if of == *pid {
                let mut b = [0u16; 128];
                let n = GetClassNameW(h, &mut b) as usize;
                v.push((String::from_utf16_lossy(&b[..n]), IsWindowVisible(h).as_bool()));
            }
        }
        true.into()
    }
    let mut seen = (o.pid, Vec::new());
    let end = Instant::now() + Duration::from_secs(5);
    while !seen.1.iter().any(|w: &(String, bool)| w.0 == "iphone-mcp.session") && Instant::now() < end {
        seen.1.clear();
        // SAFETY: as above.
        unsafe { EnumWindows(Some(one), LPARAM(&raw mut seen as isize)) }.unwrap();
        std::thread::sleep(Duration::from_millis(50));
    }
    println!("{:?}", seen.1);
    assert!(seen.1.iter().any(|w| w.0 == "iphone-mcp.session"));
    // Windows adds hidden ones of its own for text input
    assert!(seen.1.iter().all(|w| !w.1 && ["iphone-mcp.session", "IME", "MSCTFIME UI"].contains(&w.0.as_str())), "{:?}", seen.1);
}
