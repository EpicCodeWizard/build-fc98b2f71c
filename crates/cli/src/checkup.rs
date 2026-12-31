//! `iphone-mcp doctor`: goes through everything between this PC and the iPhone, says in plain words what is wrong, and one next step.
//! It only looks: nothing is started, switched or sent. Its text can be passed on as it is, so it names no person, PC, phone or number.

use pipe::hold::Hold;
use pipe::{Connection, Hello};
use proto::wire::{self, Call};
use proto::{Diagnosis, PhoneInfo, SetupAction};
use setup::{apple, driver};
use winbase::setup::{net, sys};

/// Windows 10 1809: the installer asks for it, too.
const OLDEST_WINDOWS: u32 = 17763;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Is {
    Fine,
    /// Worth a look.
    Wrong,
    /// It could not be looked up, or not now. Never the same as fine.
    Unknown,
    /// Neither fine nor a fault, and no reason to look again: a switch the user may leave off, or what only shows in use.
    Aside,
}

#[derive(Clone, Debug, PartialEq)]
struct Line {
    is: Is,
    what: String,
    detail: String,
    /// What ends it. The first one is the next step.
    next: Option<String>,
}

fn fine(what: &str, detail: impl Into<String>) -> Line {
    Line { is: Is::Fine, what: what.into(), detail: detail.into(), next: None }
}

fn unknown(what: &str, detail: impl Into<String>) -> Line {
    Line { is: Is::Unknown, what: what.into(), detail: detail.into(), next: None }
}

fn wrong(what: &str, detail: impl Into<String>, next: impl Into<String>) -> Line {
    Line { is: Is::Wrong, what: what.into(), detail: detail.into(), next: Some(next.into()) }
}

/// An iPhone as Windows sees it.
#[derive(Clone, Copy, Debug)]
struct Plugged {
    /// Our driver, and not Apple's.
    ours: bool,
    /// usbipd-win gave it to Linux.
    wsl: bool,
}

enum Behind {
    Off,
    /// Another program holds the phone, and it isn't ours.
    Foreign,
    Silent(String),
    /// Of another version, so it can't be asked.
    Other,
    Runs {
        /// Its app package, if it has one.
        package: Option<String>,
        phones: Result<Vec<(PhoneInfo, Asked)>, String>,
    },
}

/// None: that phone isn't here. Err: why it may not be looked at now, as when the user has it in their own hands.
type Asked = Option<Result<Diagnosis, String>>;

/// Everything that was looked up. What is made of it is [`judge`], which a test can try. It has no default on purpose: what nobody
/// looked up must not pass for fine. None: it could not be looked up.
struct Facts {
    windows: Option<u32>,
    /// `doctor` itself runs as administrator.
    raised: Option<bool>,
    /// The bundled driver files, and what is wrong with them.
    files: Option<Result<(), String>>,
    stopped: Option<bool>,
    paused: Option<bool>,
    plugged: Result<Vec<Plugged>, String>,
    internet: Result<bool, String>,
    adapter_off: bool,
    undo: bool,
    apple_runs: bool,
    /// Of the version with the name from before: its name if it still runs, what is left of it, and entries of AI apps.
    before: Option<String>,
    left: Vec<String>,
    entries: Vec<observer::entries::Entry>,
    packages: Vec<(bool, &'static str, String)>,
    behind: Behind,
}

fn judge(f: &Facts) -> Vec<Line> {
    let mut v = Vec::new();
    if f.stopped.is_none() || f.paused.is_none() {
        v.push(unknown("Stopped or paused", "whether you did either could not be read"));
    }
    if f.stopped == Some(true) {
        v.push(wrong("Stopped", "you turned iphone-mcp off, so no AI can use the iPhone", "To use it again, run `iphone-mcp.exe start` in a terminal"));
    }
    if f.paused == Some(true) {
        v.push(wrong("Paused", "you paused it: an AI can look, and sends nothing", "To let it go on, run `iphone-mcp.exe resume` in a terminal"));
    }
    v.push(match f.windows {
        None => unknown("Windows", "its version could not be read"),
        Some(n) if n < OLDEST_WINDOWS => wrong("Windows", format!("build {n} is too old"), "Update Windows to version 1809 or newer"),
        Some(n) => fine("Windows", format!("{}, build {n}", if n >= 22000 { "11" } else { "10, which was never tried" })),
    });
    v.push(match f.raised {
        None => unknown("Rights", "Windows doesn't say whether this window runs as administrator"),
        Some(true) => fine("Rights", "this window runs as administrator. An AI app should not: start it in the ordinary way"),
        Some(false) => fine("Rights", "ordinary, as it should be. Windows asks for permission only when a driver or a firewall rule changes"),
    });
    v.push(match &f.files {
        None => unknown("Files of the USB driver", "they could not be checked"),
        Some(Ok(())) => fine("Files of the USB driver", "complete and signed"),
        Some(Err(e)) => wrong("Files of the USB driver", e, "Install iphone-mcp again"),
    });
    if let Some(name) = &f.before {
        v.push(wrong("Older version", format!("{name} still runs and holds the iPhone"), "Run `iphone-mcp.exe start`, which takes over from it"));
    }
    v.extend(f.left.iter().map(|d| fine("Left by the older version", format!("{d}: it goes by itself, as far as it isn't in use"))));
    v.extend(f.entries.iter().map(|e| wrong(e.app, format!("its entry \"{}\" starts the older version, which is gone", e.name), &*e.change)));
    let air = matches!(&f.behind, Behind::Runs { phones: Ok(p), .. } if p.iter().any(|p| p.0.state == proto::PhoneState::Ready));
    let plugged = f.plugged.as_deref().unwrap_or_default();
    if let Err(e) = &f.plugged {
        v.push(unknown("Cable", format!("Windows' device list can't be read, so it isn't known whether an iPhone is plugged in: {e}. If that stays so, restart the PC")));
    } else if plugged.is_empty() && !air {
        v.push(wrong("Cable", "Windows sees no iPhone", "Connect the iPhone with a data cable, straight to a USB port of the PC, and unlock it"));
    }
    for (i, p) in plugged.iter().enumerate() {
        let what = if plugged.len() == 1 { "Cable".into() } else { format!("Cable, iPhone {}", i + 1) };
        v.push(match p {
            Plugged { wsl: true, .. } => wrong(&what, "this iPhone is given to Linux (WSL) by usbipd", "Take it back with `usbipd unbind`, or leave it to Linux"),
            Plugged { ours: true, .. } => fine(&what, "connected, on iphone-mcp's USB driver. iTunes and Apple Devices don't see it: `iphone-mcp.exe release` gives it back"),
            _ => fine(&what, "connected, on Apple's USB driver. The setup changes that, and Windows asks for permission once"),
        });
    }
    match &f.behind {
        Behind::Off => v.push(fine("Background process", "not running. It starts when an AI uses the iPhone")),
        Behind::Foreign => v.push(wrong("Background process", "not running, but another program is using the iPhone", "Close the other program that uses the iPhone")),
        Behind::Silent(e) => v.push(wrong("Background process", format!("it doesn't answer: {e}"), "Run `iphone-mcp.exe stop`, then `iphone-mcp.exe start`")),
        Behind::Other => v.push(wrong("Background process", "it is of another version than this program", "Restart your AI app. If that doesn't help, run `iphone-mcp.exe stop`, then `iphone-mcp.exe start`")),
        Behind::Runs { package, phones } => {
            v.push(match package {
                None => fine("Background process", "running"),
                Some(p) => wrong("Background process", format!("running inside the app package {p}, which may keep its files apart"), "Run `iphone-mcp.exe stop`, then `iphone-mcp.exe start`"),
            });
            match phones {
                Err(e) => v.push(wrong("iPhones", e, "Run `iphone-mcp.exe stop`, then `iphone-mcp.exe start`")),
                Ok(all) => all.iter().enumerate().for_each(|(i, (p, d))| v.extend(phone(&if all.len() == 1 { "iPhone".into() } else { format!("iPhone {}", i + 1) }, p, d))),
            }
            if matches!(phones, Ok(all) if all.iter().all(|p| p.1.is_none())) && !plugged.is_empty() {
                v.push(unknown("iPhone", "it is plugged in, but the background process doesn't know it yet"));
            }
        }
    }
    v.extend(f.packages.iter().map(|(ok, what, detail)| Line { is: if *ok { Is::Fine } else { Is::Wrong }, what: (*what).into(), detail: detail.clone(), next: None }));
    v.push(match &f.internet {
        Ok(false) => fine("Internet", "not through the iPhone"),
        Ok(true) => wrong("Internet", "this PC uses the iPhone's connection. That is a setting of Windows, which iphone-mcp doesn't change", "If you don't want that, unplug the iPhone"),
        Err(e) => unknown("Internet", format!("whether it goes through the iPhone could not be looked up: {e}")),
    });
    if f.adapter_off {
        v.push(fine("The iPhone's network adapter", net::TURNED_OFF));
    }
    v.push(fine("Changes to undo", if f.undo { "the USB driver. `iphone-mcp.exe uninstall` undoes it" } else { "none" }));
    v.push(fine("Apple's own service", if f.apple_runs { "running" } else { "not running, and not needed" }));
    v
}

fn phone(what: &str, p: &PhoneInfo, d: &Asked) -> Vec<Line> {
    let about = [p.model.as_str(), &if p.ios.is_empty() { String::new() } else { format!("iOS {}", p.ios) }].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
    let mut v = vec![fine(what, if about.is_empty() { "known".into() } else { about })];
    let Some(d) = d else {
        // it isn't here now, and that is no fault
        v.push(fine(what, p.next_step.clone().unwrap_or_else(|| "not in reach now".into())));
        return v;
    };
    let d = match d {
        Ok(d) => d,
        Err(e) => {
            v.push(unknown(what, format!("not looked at: {e}")));
            return v;
        }
    };
    let cause = d.cause.as_ref();
    for c in &d.checks {
        let next = cause.filter(|e| c.ok == Some(false) && e.detail == c.detail).map(|e| {
            let by_hand = e.user_action.clone().unwrap_or_default();
            // the PC does it itself, once it is asked
            let word = match d.fix {
                Some(SetupAction::Repair) => Some("repair"),
                Some(_) => Some("next"),
                None => None,
            };
            match word {
                Some(w) if by_hand.is_empty() => format!("Ask your AI to set the iPhone up, or type `setup {w}` in `iphone-mcp.exe shell`"),
                Some(w) => format!("{by_hand}. Or ask your AI to set the iPhone up, or type `setup {w}` in `iphone-mcp.exe shell`"),
                None if by_hand.is_empty() => "Ask your AI to run `diagnose`".into(),
                None => by_hand,
            }
        });
        let is = match (c.ok, c.name.as_str()) {
            (Some(true), _) => Is::Fine,
            // the end says itself that nobody looked at the picture
            (_, "notifications" | "mouse") | (None, "video") => Is::Aside,
            (Some(false), _) => Is::Wrong,
            (None, _) => Is::Unknown,
        };
        v.push(Line { is, what: format!("{what}: {}", title(&c.name)), detail: c.detail.clone(), next });
    }
    // it is not well, and no line above says so
    if !d.healthy && !v.iter().any(|l| l.is == Is::Wrong) {
        let (why, next) = cause.map_or(("something is wrong".into(), None), |e| (e.detail.clone(), e.user_action.clone()));
        v.push(wrong(what, why, next.unwrap_or_else(|| "Ask your AI to run `diagnose`".into())));
    }
    v
}

fn title(check: &str) -> &str {
    match check {
        "pc_free" => "free to use",
        "usb" => "cable",
        "usb_mode" => "USB driver",
        "driver_return" => "driver from an earlier run",
        "network_adapter" => "network adapter",
        "internet" => "internet",
        "unlocked" => "lock",
        "bluetooth" => "Bluetooth on this PC",
        "input" => "keyboard and pointer",
        "mouse" => "scrolling",
        "assistive_touch" => "AssistiveTouch",
        "video" => "picture",
        "tested" => "tested before",
        other => other,
    }
}

/// What the lines come to: one cause and one next step. `asked`: the background process told about the iPhones.
fn verdict(v: &[Line], asked: bool) -> String {
    let wrong = || v.iter().filter(|l| l.is == Is::Wrong);
    // the first that has a next step, else the first
    match wrong().find(|l| l.next.is_some()).or_else(|| wrong().next()) {
        Some(l) => {
            let more = wrong().count() - 1;
            let more = if more > 0 { format!("\n({more} more marked `look` above. Do this first, then run `doctor` again.)") } else { String::new() };
            format!("What is wrong: {}: {}.\nNext step: {}.{more}", l.what, l.detail.trim_end_matches('.'), l.next.as_deref().unwrap_or("Look under Troubleshooting in README.md").trim_end_matches('.'))
        }
        None if v.iter().any(|l| l.is == Is::Unknown) => {
            let next = if asked { "run `iphone-mcp.exe doctor` again in a minute" } else { "run `iphone-mcp.exe start`, then `iphone-mcp.exe doctor` again" };
            format!("Nothing wrong was found, but not everything could be looked at: see the lines marked `?`. So this doesn't mean that all is fine.\nNext step: {next}.")
        }
        None if asked => "Nothing is wrong, as far as can be seen without touching the iPhone. If something still fails, ask your AI to run `diagnose`: it also tries the picture and the pointer.".into(),
        None => "Nothing is wrong so far. Trust, Bluetooth and AssistiveTouch can only be seen while the background process runs.\nNext step: run `iphone-mcp.exe start`, then `iphone-mcp.exe doctor` again.".into(),
    }
}

/// Words that say whose PC and phone this is, and what stands for them. All of the text goes through [`Names::hide`].
struct Names(Vec<(String, String)>);

impl Names {
    fn new(users: &[String], pcs: &[String], phones: &[PhoneInfo]) -> Names {
        let mut v = Vec::new();
        let mut add = |from: &str, to: &str| {
            let from = from.trim();
            // these say nothing of anybody, and stand in every other sentence
            if !from.is_empty() && !["iphone", "pc"].iter().any(|w| from.eq_ignore_ascii_case(w)) {
                v.push((from.to_owned(), to.to_owned()));
            }
        };
        for u in users.iter().map(|u| u.trim()) {
            if u.chars().count() == 1 {
                // a letter is only a name where a folder is
                add(&format!(r"\{u}"), r"\YOU");
                add(&format!("/{u}"), "/YOU");
                continue;
            }
            add(u, "YOU");
            // Windows' short form of a folder
            let short: String = u.chars().filter(|c| !matches!(c, ' ' | '.')).take(6).collect();
            if u.chars().count() > 8 || u.contains([' ', '.']) {
                (1..5).for_each(|n| add(&format!("{short}~{n}"), "YOU"));
            }
        }
        for (i, p) in phones.iter().enumerate() {
            let to = if phones.len() == 1 { "the iPhone".into() } else { format!("iPhone {}", i + 1) };
            add(&p.id, &to);
            add(&p.id.replace('-', ""), &to);
            add(&p.name, &to);
        }
        pcs.iter().for_each(|p| add(p, "this PC"));
        // of two that contain each other the longer one
        v.sort_by_key(|(f, _)| std::cmp::Reverse(f.len()));
        Names(v)
    }

    fn hide(&self, t: &str) -> String {
        let t = self.0.iter().fold(t.to_owned(), |t, (from, to)| replace(&t, from, to));
        no_serials(&t)
    }
}

/// Whole words only, whatever the case, as Windows takes paths and names.
fn replace(t: &str, from: &str, to: &str) -> String {
    let (hay, want): (Vec<char>, Vec<char>) = (t.chars().collect(), from.chars().collect());
    let same = |a: &char, b: &char| a == b || a.to_lowercase().eq(b.to_lowercase());
    let inside = |a: Option<&char>, b: Option<&char>| a.zip(b).is_some_and(|(a, b)| a.is_alphanumeric() && b.is_alphanumeric());
    let (mut out, mut i) = (String::with_capacity(t.len()), 0);
    while i < hay.len() {
        let end = i + want.len();
        let whole = || !inside(i.checked_sub(1).and_then(|p| hay.get(p)), want.first()) && !inside(want.last(), hay.get(end));
        if end <= hay.len() && hay[i..end].iter().zip(&want).all(|(a, b)| same(a, b)) && whole() {
            out.push_str(to);
            i = end;
        } else {
            out.push(hay[i]);
            i += 1;
        }
    }
    out
}

/// An iPhone's serial number by its shape, for one that nobody told about: 24 hex digits, or 40 on older ones, with or without a dash.
fn no_serials(t: &str) -> String {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '-';
    let (mut out, mut rest) = (String::with_capacity(t.len()), t);
    while !rest.is_empty() {
        let (run, more) = rest.split_at(rest.find(|c: char| !word(c)).unwrap_or(rest.len()));
        let digits: String = run.chars().filter(|c| *c != '-').collect();
        let serial = matches!(digits.len(), 24 | 40) && digits.chars().all(|c| c.is_ascii_hexdigit());
        out += if serial { "(its serial number)" } else { run };
        let (gap, more) = more.split_at(more.find(word).unwrap_or(more.len()));
        out += gap;
        rest = more;
    }
    out
}

fn told(head: &str, v: &[Line], asked: bool, names: &Names) -> String {
    let mut t = format!("{head}\n\n");
    for l in v {
        t += &format!("{} {}: {}\n", match l.is { Is::Fine => "ok  ", Is::Wrong => "look", Is::Unknown => "?   ", Is::Aside => "-   " }, l.what, l.detail.split_whitespace().collect::<Vec<_>>().join(" "));
    }
    t += &format!("\n{}\n", verdict(v, asked));
    let t = names.hide(&t);
    let you = if t.contains("YOU") { "YOU stands for your Windows user name. " } else { "" };
    format!("{t}\n{you}What was tested on a real iPhone, and what never: `iphone-mcp.exe doctor --tested`.\nYou can pass this text on: it leaves out your name, the names of this PC and the iPhone, and its serial number.")
}

/// Every file of the driver is there, and is the one that belongs there.
fn whole() -> Result<(), String> {
    driver::PACKAGE.iter().map(|f| f.0).chain(["libusb0.cat"]).try_for_each(|f| driver::bundled(f).map(drop))
}

/// Why nothing is known of the iPhones. Not in the words of the error: they may hold a name, and without the list nobody knows which.
fn no_list(e: &proto::Error) -> String {
    format!("the background process doesn't tell which ones it knows ({:?})", e.code)
}

fn look_up() -> (Facts, Vec<PhoneInfo>) {
    let report = setup::check();
    let files = report.items.iter().find(|i| i.id == "libusb-package").map(|i| if i.ok { whole() } else { Err(i.detail.clone()) });
    let hold = Hold::ours();
    let hello = || Hello { client: "iphone-mcp doctor".into(), build: 0 };
    let before = winbase::before::name();
    let runs = before.filter(|n| pipe::observer_pipe_of(n).is_ok_and(|p| !matches!(Connection::open(&p, &hello()), Err(pipe::ConnectError::Missing))));
    let folder = before.and_then(|_| sys::local_app_data()).map(|d| winbase::before::folders(&d)).and_then(|f| f.1).filter(|d| d.exists());
    let program = before.and_then(|_| std::env::current_exe().ok()).and_then(|e| winbase::before::install(&e));
    let (mut known, mut package) = (Vec::new(), None);
    let behind = match pipe::observer_pipe().map(|n| Connection::open(&n, &hello())) {
        Ok(Ok(c)) if c.version != wire::VERSION => Behind::Other,
        Ok(Ok(c)) => {
            package = winbase::package::identity_of_pid(c.pid);
            let list = c.call(Call::Phones(Default::default())).map_err(|e| no_list(&e));
            let all = list.and_then(|a| serde_json::from_value::<Vec<PhoneInfo>>(a.body["phones"].clone()).map_err(|_| "the list of them can't be read".into()));
            known = all.clone().unwrap_or_default();
            let ask = |p: PhoneInfo| {
                let here = p.state != proto::PhoneState::Unplugged;
                let d = here.then(|| c.call(Call::CheckUp { phone: p.id.clone() }).map_err(|e| e.detail).and_then(|a| serde_json::from_value(a.body).map_err(|_| "the answer about it can't be read".into())));
                (p, d)
            };
            Behind::Runs { package: package.clone(), phones: all.map(|v| v.into_iter().map(ask).collect()) }
        }
        Ok(Err(pipe::ConnectError::Missing)) if usb::amds::listener_pid(usb::csmuxd::PORT, true) != 0 => Behind::Foreign,
        Ok(Err(pipe::ConnectError::Missing)) => Behind::Off,
        Ok(Err(pipe::ConnectError::Stuck(_))) => Behind::Silent("it hangs".into()),
        Ok(Err(pipe::ConnectError::Other(e))) | Err(e) => Behind::Silent(e),
    };
    let own = winbase::package::identity();
    let facts = Facts {
        windows: windows_build(),
        raised: winbase::elevate::seen_above_the_user(),
        files,
        stopped: hold.as_ref().map(|h| h.is_off()),
        paused: hold.as_ref().map(|h| h.is_paused()),
        plugged: driver::phones_now().map(|all| all.iter().map(|(d, _)| Plugged { ours: driver::bound(d), wsl: driver::shared_with_wsl(d) }).collect()),
        internet: net::through_phone().map(|t| t.is_some()),
        adapter_off: net::turned_off(),
        undo: driver::state_file().is_some(),
        apple_runs: apple::usbmux_running(),
        before: runs.map(str::to_owned),
        left: folder.into_iter().chain(program).map(|d| d.display().to_string()).collect(),
        entries: observer::entries::old(),
        packages: crate::info::package_lines(own.as_deref(), winbase::package::redirected().as_deref(), package.is_some().then_some(None), &crate::uninstall::strays()),
        behind,
    };
    (facts, known)
}

fn windows_build() -> Option<u32> {
    use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
    let n = sys::reg_string(HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", "CurrentBuildNumber", sys::View::Default);
    n.and_then(|n| n.trim().parse().ok())
}

/// 1: something is worth a look, or could not be looked at.
pub fn run() -> i32 {
    let (facts, phones) = look_up();
    let lines = judge(&facts);
    let asked = matches!(&facts.behind, Behind::Runs { phones: Ok(_), .. });
    let head = format!("iphone-mcp {} ({})", env!("CARGO_PKG_VERSION"), crate::info::exe());
    println!("{}", told(&head, &lines, asked, &Names::new(&users(), &pcs(), &phones)));
    lines.iter().any(|l| matches!(l.is, Is::Wrong | Is::Unknown)) as i32
}

/// The user's name, and that of the profile's folder, which can be another one.
fn users() -> Vec<String> {
    let folder = std::env::var("USERPROFILE").ok().and_then(|h| h.rsplit(['\\', '/']).next().map(str::to_owned));
    folder.into_iter().chain(std::env::var("USERNAME").ok()).collect()
}

/// What this PC is called: cut off at 15 characters, whole, and by Bluetooth, where it can be another name.
fn pcs() -> Vec<String> {
    let whole = sys::reg_string(sys::HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters", "NV Hostname", sys::View::Default);
    std::env::var("COMPUTERNAME").ok().into_iter().chain(whole).chain(observer::bluetooth_name()).collect()
}

pub fn tested() -> i32 {
    println!("iphone-mcp {}\n{}", env!("CARGO_PKG_VERSION"), proto::tested::text());
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use proto::{Check, Code, Error, PhoneState};

    fn good() -> Facts {
        Facts {
            windows: Some(26300),
            raised: Some(false),
            files: Some(Ok(())),
            stopped: Some(false),
            paused: Some(false),
            plugged: Ok(vec![Plugged { ours: true, wsl: false }]),
            internet: Ok(false),
            adapter_off: false,
            undo: true,
            apple_runs: true,
            before: None,
            left: vec![],
            entries: vec![],
            packages: vec![],
            behind: Behind::Off,
        }
    }

    fn info() -> PhoneInfo {
        let v = serde_json::json!({ "id": "ABCDEF01-0123456789ABCDEF", "name": "Maria's phone", "model": "iPhone 14 Plus", "ios": "26.4.2", "state": "ready", "locked": false, "notifications": "on", "usb_mode": "control", "controlled_by": null, "next_step": null });
        serde_json::from_value(v).unwrap()
    }

    fn sick(e: Error, name: &str, fix: Option<SetupAction>) -> Diagnosis {
        let checks = vec![Check { name: "usb".into(), ok: Some(true), detail: "Connected".into() }, Check { name: name.into(), ok: Some(false), detail: e.detail.clone() }, Check { name: "notifications".into(), ok: Some(false), detail: "Off. Optional".into() }];
        Diagnosis { healthy: false, cause: Some(e), fix, checks, timings: Vec::new() }
    }

    fn with(d: Diagnosis) -> Facts {
        Facts { behind: Behind::Runs { package: None, phones: Ok(vec![(info(), Some(Ok(d)))]) }, ..good() }
    }

    fn end(f: &Facts) -> String {
        verdict(&judge(f), true)
    }

    #[test]
    fn one_cause_and_one_next_step() {
        assert!(judge(&good()).iter().all(|l| l.is == Is::Fine));
        assert!(end(&good()).starts_with("Nothing is wrong"));
        assert!(verdict(&judge(&good()), false).contains("iphone-mcp.exe start"), "what can't be seen from here isn't called fine");
        let cases: [(Facts, &str, &str); 9] = [
            (Facts { stopped: Some(true), plugged: Ok(vec![]), ..good() }, "Stopped", "iphone-mcp.exe start"),
            (Facts { paused: Some(true), ..good() }, "Paused", "iphone-mcp.exe resume"),
            (Facts { windows: Some(17134), ..good() }, "too old", "Update Windows"),
            (Facts { files: Some(Err("not found next to the app".into())), ..good() }, "not found", "Install iphone-mcp again"),
            (Facts { plugged: Ok(vec![]), ..good() }, "sees no iPhone", "data cable"),
            (Facts { plugged: Ok(vec![Plugged { ours: false, wsl: true }]), ..good() }, "Linux", "usbipd unbind"),
            (Facts { behind: Behind::Foreign, ..good() }, "another program", "Close"),
            (Facts { behind: Behind::Other, ..good() }, "another version", "Restart your AI app"),
            (Facts { internet: Ok(true), ..good() }, "iPhone's connection", "unplug the iPhone"),
        ];
        for (f, why, next) in &cases {
            let t = end(f);
            let (w, n) = t.split_once("\nNext step: ").unwrap_or_else(|| panic!("{t}"));
            assert!(w.contains(why) && n.contains(next), "{t}");
            assert_eq!(t.matches("Next step").count(), 1);
        }
    }

    #[test]
    fn the_phones_own_cause_is_told_with_its_step() {
        let trust = sick(Error::new(Code::NotTrusted, "The phone does not trust this PC").user("Unlock the iPhone, tap Trust and enter the passcode"), "trust", Some(SetupAction::Next));
        let t = end(&with(trust));
        assert!(t.contains("iPhone: trust: The phone does not trust this PC") && t.contains("tap Trust") && t.contains("`setup next`") && !t.contains("more marked"), "{t}");
        let bond = sick(Error::new(Code::BondStale, "The phone is paired but does not listen"), "input", Some(SetupAction::Repair));
        assert!(end(&with(bond)).contains("Next step: Ask your AI") && judge(&with(sick(Error::new(Code::BondStale, "x"), "input", None))).iter().any(|l| l.what.ends_with("notifications") && l.is == Is::Aside), "an option that is off is no fault");
    }

    #[test]
    fn what_could_not_be_looked_up_is_never_called_fine() {
        let phones = |p| Facts { behind: Behind::Runs { package: None, phones: Ok(p) }, ..good() };
        // as the background process tells it when the phone doesn't say how its switch stands
        let silent = |name: &str| with(Diagnosis { healthy: true, cause: None, fix: None, checks: vec![Check { name: name.into(), ok: None, detail: "It doesn't say".into() }], timings: vec![] });
        let cases = [
            silent("assistive_touch"),
            silent("bluetooth"),
            Facts { raised: None, ..good() },
            Facts { windows: None, ..good() },
            Facts { plugged: Err("no answer".into()), ..good() },
            Facts { files: None, ..good() },
            Facts { stopped: None, ..good() },
            Facts { paused: None, ..good() },
            Facts { internet: Err("no answer".into()), ..good() },
            phones(vec![(info(), Some(Err("the user has it in their own hands".into())))]),
            phones(vec![]),
        ];
        for (i, f) in cases.iter().enumerate() {
            let v = judge(f);
            assert_eq!(v.iter().filter(|l| l.is == Is::Unknown).count(), 1, "{i}");
            for asked in [true, false] {
                let t = told("x", &v, asked, &Names::new(&[], &[], &[]));
                assert!(t.contains("\n?    ") && t.contains("doesn't mean that all is fine") && !t.contains("Nothing is wrong") && t.matches("Next step").count() == 1, "{i}: {t}");
            }
        }
        let blind = Facts { plugged: Err("no answer".into()), ..good() };
        assert!(judge(&blind).iter().any(|l| l.what == "Cable" && l.detail.contains("device list can't be read")));
        assert!(!judge(&blind).iter().any(|l| l.detail.contains("sees no iPhone")), "nobody knows that");
        // what only shows in use is no reason to look again, and is still not called fine
        for name in ["mouse", "notifications", "video"] {
            let v = judge(&silent(name));
            assert!(v.iter().any(|l| l.is == Is::Aside) && verdict(&v, true).starts_with("Nothing is wrong"), "{name}");
            assert!(told("x", &v, true, &Names::new(&[], &[], &[])).contains("\n-    iPhone: "), "{name}");
        }
        // what is wrong goes first
        assert!(end(&Facts { windows: None, internet: Ok(true), ..good() }).starts_with("What is wrong: Internet"));
    }

    #[test]
    fn a_fault_without_a_line_or_a_next_step_is_still_a_fault() {
        let bad = |cause| Diagnosis { healthy: false, cause, fix: None, checks: vec![Check { name: "usb".into(), ok: Some(true), detail: "Connected".into() }], timings: vec![] };
        assert!(end(&with(bad(None))).starts_with("What is wrong: iPhone: something is wrong"));
        assert!(end(&with(bad(Some(Error::new(Code::Internal, "It broke"))))).starts_with("What is wrong: iPhone: It broke"));
        let t = end(&Facts { packages: vec![(false, "App package", "started inside X".into())], ..good() });
        assert!(t.starts_with("What is wrong: App package") && t.contains("Next step: Look under Troubleshooting"), "{t}");
    }

    #[test]
    fn a_phone_that_works_without_the_cable_needs_none() {
        let well = Diagnosis { healthy: true, cause: None, fix: None, checks: vec![], timings: vec![] };
        let f = Facts { plugged: Ok(vec![]), ..with(well) };
        assert!(judge(&f).iter().all(|l| l.is == Is::Fine));
        // one that is only known and not here is no phone in reach
        let away = PhoneInfo { state: PhoneState::Unplugged, ..info() };
        let f = Facts { plugged: Ok(vec![]), behind: Behind::Runs { package: None, phones: Ok(vec![(away, None)]) }, ..good() };
        assert!(end(&f).contains("sees no iPhone"));
    }

    #[test]
    fn nobody_is_named_in_the_text() {
        let e = observer::entries::Entry { app: "Claude Desktop", name: "iphone".into(), change: r#"change the `command` to "C:\\Users\\Me\\AppData\\x.exe""#.into() };
        let d = sick(Error::new(Code::PhoneInUse, "On MARIA-PC something uses maria's PHONE, ABCDEF01-0123456789ABCDEF, from c:\\users\\me\\tool.exe"), "pc_free", None);
        let f = Facts { entries: vec![e], left: vec![r"C:\Users\Me\AppData\Local\old".into()], ..with(d) };
        let names = Names::new(&["Me".into()], &["Maria-PC".into()], &[info()]);
        let t = told(r"iphone-mcp 0 (C:\Users\Me\AppData\Local\Programs\x.exe)", &judge(&f), true, &names);
        assert!(!t.to_lowercase().contains("maria") && !t.to_lowercase().contains(r"users\\me") && !t.to_lowercase().contains(r"users\me") && !t.to_lowercase().contains("abcdef01"), "{t}");
        assert!(t.contains(r"C:\Users\YOU\AppData") && t.contains(r"C:\\Users\\YOU") && t.contains("YOU stands for") && t.contains("On this PC something uses the iPhone"), "{t}");
        // a phone that is just called iPhone leaves the sentences whole
        let plain = Names::new(&[], &["PC".into()], &[PhoneInfo { name: "iPhone".into(), ..info() }]);
        assert_eq!(plain.hide("Unlock the iPhone, on the PC"), "Unlock the iPhone, on the PC");
    }

    #[test]
    fn no_form_of_a_name_stays_in_the_text() {
        let names = Names::new(
            &["Me".into(), "LongUserName".into(), "Q".into()],
            // Windows' own name is cut off at 15 characters
            &["A-PC-WITH-A-LON".into(), "A-PC-with-a-long-name".into(), "Kitchen radio".into()],
            &[info()],
        );
        for (from, to) in [
            (r"C:\Users\Me\x.exe", r"C:\Users\YOU\x.exe"),
            (r"D:\me\builds and D:/Me/builds", r"D:\YOU\builds and D:/YOU/builds"),
            (r"D:\\Me\\builds", r"D:\\YOU\\builds"),
            ("it runs for me.", "it runs for YOU."),
            (r"D:\old_longusername\x", r"D:\old_YOU\x"),
            (r"D:\LONGUS~1\x", r"D:\YOU\x"),
            (r"D:\q\x, a Q", r"D:\YOU\x, a Q"),
            ("the name of the menu", "the name of the menu"),
            ("on A-PC-WITH-A-LONG-NAME", "on this PC"),
            ("on a-pc-with-a-lon.", "on this PC."),
            ("next to \"KITCHEN RADIO\"", "next to \"this PC\""),
            ("maria's phone, ABCDEF01-0123456789ABCDEF", "the iPhone, the iPhone"),
            (r"USB\VID_05AC\abcdef010123456789abcdef", r"USB\VID_05AC\the iPhone"),
            // one that is not in the list
            ("ABCDEF02-0123456789ABCDEF, ABCDEF020123456789ABCDEF", "(its serial number), (its serial number)"),
        ] {
            assert_eq!(names.hide(from), to);
        }
        // nobody knows the phones: nothing of the error is told that could name one
        let e = Error::new(Code::Internal, "Maria's phone, ABCDEF01-0123456789ABCDEF, broke it");
        let f = Facts { behind: Behind::Runs { package: None, phones: Err(no_list(&e)) }, plugged: Err("ABCDEF010123456789ABCDEF gave no answer".into()), ..good() };
        let t = told("x", &judge(&f), true, &Names::new(&[], &[], &[])).to_lowercase();
        assert!(t.contains("internal") && !t.contains("maria") && !t.contains("0123456789abcdef"), "{t}");
    }
}
