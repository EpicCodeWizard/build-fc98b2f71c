//! The driver switch needs admin; the observer must not have it. So one small elevated process,
//! this exe again, does the switching for as long as the observer lives: one prompt, once.
//!
//! A later switch can't do without it, even with both packages installed: `DiInstallDevice` puts a driver that is in the driver
//! store already on a device, and fails with ERROR_ACCESS_DENIED for a caller without administrator privileges
//! (<https://learn.microsoft.com/en-us/windows/win32/api/newdev/nf-newdev-diinstalldevice>).
//!
//! What it accepts is five actions and, for two of them, a phone that must be an iPhone Windows
//! sees right now. No path, command line or registry key comes from the caller: the firewall rule
//! is for this process's own exe. Its pipe has a
//! random name, one instance, and this logon session only; it serves exactly the process that
//! started it, checked by pid (held open, so it can't be reused) and by exe, and that process
//! checks the helper the same way. Code running as this user could still inject into the
//! observer, which Windows doesn't treat as a boundary: even then these actions are all it
//! gets.
//!
//! What can't be solved here: the user approves the exe in Windows' prompt. When it sits in a
//! folder the user can write, any program of that user can replace it before the prompt, and gets
//! what the user grants. Only installing it in Program Files prevents that. A stray DLL beside it
//! is no way in: the exe loads libraries from System32 only (see `winbase::dll`).
//!
//! When the observer ends, however it ends, the phone stays on our driver: on Apple's it is a network adapter too, and
//! Windows may take its internet for this PC's. It goes back when the user asks for it, or uninstalls. Only a switch that
//! failed half way is undone at the end.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use pipe::frame::{Reader, Writer};
use pipe::win::{self, Event, OpenError, Owned, Pipe, Security};
use proto::{Code, Error};
use serde::{Deserialize, Serialize};
use winbase::elevate;
use winbase::setup::{Log, Opts, sys};

use crate::machine::Win;
use crate::{apple, driver};

/// `iphone-mcp.exe elevated <parent pid> <token>`
pub const VERB: &str = "elevated";

const FIRST_CLIENT: Duration = Duration::from_secs(60);
const MAX_REQUEST: u32 = 4096;
/// The longest step: a full undo waits for several re-enumerations.
const STEP: Duration = Duration::from_secs(240);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Ping,
    Bind { phone: String },
    Release { phone: String },
    Restore,
    AllowWireless,
    RemoveWireless,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    id: u64,
    action: Action,
}

#[derive(Serialize, Deserialize)]
struct Reply {
    id: u64,
    result: proto::Result<String>,
    log: Vec<String>,
}

fn pipe_name(token: &str) -> String {
    format!(r"\\.\pipe\iphone-mcp.elevated.{token}")
}

/// What the helper can do to the PC.
pub trait Steps {
    /// Instance ids of the iPhones plugged in now.
    fn present(&self) -> Vec<String>;
    /// Of every iPhone Windows remembers.
    fn known(&self) -> Vec<String>;
    /// Of those on our driver, plugged in or not.
    fn ours(&self) -> Vec<String>;
    /// Whether one of those is plugged in. An error is no "no".
    fn ours_plugged_in(&self) -> Result<bool, String>;
    fn bind(&self, phone: &str, log: &Log) -> proto::Result<String>;
    /// `ending`: the helper is on its way out, and a newer one may have the phone by now.
    fn release(&self, phone: &str, ending: bool, log: &Log) -> proto::Result<String>;
    fn restore(&self, log: &Log) -> proto::Result<String>;
    fn allow_wireless(&self) -> proto::Result<String>;
    fn remove_wireless(&self) -> proto::Result<String>;
}

/// The firewall's side, which lives with the wireless receiver. Both get this process's own exe.
#[derive(Clone, Copy)]
pub struct Firewall {
    /// Private networks only.
    pub allow: fn(&Path) -> Result<(), String>,
    pub remove: fn(&Path) -> Result<(), String>,
}

/// The real ones.
struct Real(Firewall);

impl Real {
    fn wireless(f: fn(&Path) -> Result<(), String>) -> proto::Result<String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string());
        exe.and_then(|e| f(&e)).map(|()| "done".into()).map_err(|e| Error::new(Code::NotPermitted, e))
    }

    fn firewall_runs() -> bool {
        sys::service_state("MpsSvc") == sys::ServiceState::Running
    }
}

impl Steps for Real {
    fn present(&self) -> Vec<String> {
        driver::present_phones().into_iter().map(|(d, _)| d.instance_id).collect()
    }

    fn known(&self) -> Vec<String> {
        Win::phones_known().into_iter().map(|n| n.id).collect()
    }

    fn ours(&self) -> Vec<String> {
        driver::phones_on_ours()
    }

    fn ours_plugged_in(&self) -> Result<bool, String> {
        driver::ours_plugged_in()
    }

    fn bind(&self, phone: &str, log: &Log) -> proto::Result<String> {
        let held = driver::held_by_wsl(phone);
        if held.map_err(|e| Error::new(Code::UsbSwitchFailed, format!("Nobody can tell whether WSL has this iPhone ({e}), so its driver stays as it is")).user("Restart the PC, then try again"))? {
            return Err(Error::new(Code::PhoneInUse, "usbipd shares this phone with WSL").user("Run `usbipd unbind` for the iPhone, then try again."));
        }
        let dll = crate::copy_libusb0_dll(&Opts::default(), log);
        if dll.failed() {
            return Err(Error::new(Code::UsbSwitchFailed, dll.message()));
        }
        driver::bind(phone, &driver::holder(), log).map(|()| "on our driver".into())
    }

    fn release(&self, phone: &str, ending: bool, log: &Log) -> proto::Result<String> {
        let me = driver::holder();
        driver::release(phone, ending.then_some(me.as_str()), log)
    }

    fn restore(&self, log: &Log) -> proto::Result<String> {
        // every part gets its turn, the driver first
        let driver = driver::restore(log);
        let rule = Real::wireless(self.0.remove);
        let dll = crate::remove_libusb0_dll();
        let dll = if dll.failed() { Err(dll.message().to_string()) } else { Ok(()) };
        join(driver, rule.map(|_| ()).map_err(|e| e.detail), Real::firewall_runs(), dll)
    }

    fn allow_wireless(&self) -> proto::Result<String> {
        Real::wireless(self.0.allow)
    }

    fn remove_wireless(&self) -> proto::Result<String> {
        Real::wireless(self.0.remove)
    }
}

/// One answer for a whole undo. A firewall that isn't running can't be asked about its rules, and
/// lets nobody in either: that is worth a word, not a failure.
fn join(driver: proto::Result<String>, rule: Result<(), String>, firewall_runs: bool, dll: Result<(), String>) -> proto::Result<String> {
    let (mut said, mut bad) = (Vec::new(), Vec::new());
    let mut user = None;
    match driver {
        Ok(m) => said.push(m),
        Err(e) => {
            user = e.user_action;
            bad.push(e.detail);
        }
    }
    match rule {
        Ok(()) => {}
        Err(_) if !firewall_runs => said.push("Windows Firewall isn't running, so its rule for iphone-mcp, if there is one, could not be removed.".into()),
        Err(e) => bad.push(format!("The firewall rule is left: {e}")),
    }
    // it goes with the program's folder
    if let Err(e) = dll {
        said.push(format!("libusb0.dll is left: {e}."));
    }
    if bad.is_empty() {
        return Ok(said.join(" "));
    }
    let mut e = Error::new(Code::UsbSwitchFailed, bad.join(" "));
    e.user_action = user;
    Err(e)
}

/// Entry of the elevated process: its exit code.
pub fn run(args: &[String], firewall: Firewall) -> i32 {
    let r = serve(args, &Real(firewall), FIRST_CLIENT);
    match r {
        Ok(()) => 0,
        Err(e) => {
            // nobody sees this console; the exit code tells the observer enough
            eprintln!("{e}");
            1
        }
    }
}

fn valid_token(t: &str) -> bool {
    t.len() == 32 && t.bytes().all(|b| b.is_ascii_hexdigit())
}

fn serve(args: &[String], steps: &dyn Steps, first: Duration) -> Result<(), String> {
    let [parent, token] = args else { return Err("bad arguments".into()) };
    let pid: u32 = parent.parse().map_err(|_| "bad arguments")?;
    if !valid_token(token) {
        return Err("bad arguments".into());
    }
    let parent = win::open_process(pid)?;
    if win::image_of(parent.0)? != win::own_image()? {
        return Err("not started by iphone-mcp".into());
    }
    if win::logon_sid_of(parent.0)? != win::logon_sid()? {
        return Err("started from another logon session".into());
    }
    let pipe = Arc::new(Pipe::serve(&pipe_name(token), &Security::this_session()?, true, 1)?);
    let ev = Event::new()?;
    let until = Instant::now() + first;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        pipe.accept(&ev, Some(left)).map_err(|e| format!("no client: {e}"))?;
        // the parent is held open, so its pid is still its own
        if pipe.client_pid() == pid && !win::wait_exit(&parent, Some(Duration::ZERO)) {
            break;
        }
        pipe.disconnect();
    }
    let mut reader = Reader::new(pipe.clone())?.limit(MAX_REQUEST);
    let mut writer = Writer::new(pipe)?;
    // only those a failed switch left on our driver
    let mut stuck = BTreeSet::new();
    // ends when the observer closes its end or dies
    while let Ok(Request { id, action }) = reader.next::<Request>(None) {
        let log = Log::new();
        // Windows' messages quote whole instance ids, and those are serial numbers. Asked before,
        // as an undo makes Windows forget some
        let mut ids = steps.known();
        let result = execute(&action, steps, &mut stuck, &log);
        ids.extend(steps.known());
        let hide = |t: &str| driver::mask(t, &ids);
        let result = result.map(|m| hide(&m)).map_err(|e| Error { detail: hide(&e.detail), ..e });
        if writer.send(&Reply { id, result, log: log.lines().iter().map(|l| hide(l)).collect() }).is_err() {
            break;
        }
    }
    for phone in stuck {
        let _ = steps.release(&phone, true, &Log::new());
    }
    Ok(())
}

fn execute(action: &Action, steps: &dyn Steps, stuck: &mut BTreeSet<String>, log: &Log) -> proto::Result<String> {
    let unknown = || Error::new(Code::NoPhone, "that iPhone is not plugged in");
    let present = |phone: &str| steps.present().into_iter().find(|p| p.eq_ignore_ascii_case(phone));
    match action {
        Action::Ping => Ok("ok".into()),
        Action::Bind { phone } => {
            let phone = present(phone).ok_or_else(unknown)?;
            // one that works already is nothing to give back, whatever comes of this
            let had = steps.ours().iter().any(|o| o.eq_ignore_ascii_case(&phone));
            let r = steps.bind(&phone, log);
            match r {
                // a failed bind undoes itself; when that failed too, the end of this process tries again
                Err(_) if !had => {
                    stuck.insert(phone);
                    forget_released(stuck, steps);
                }
                Err(_) => {}
                Ok(_) => {
                    stuck.remove(&phone);
                }
            }
            r
        }
        Action::Release { phone } => {
            // one that is on our driver may be unplugged, from this run or an earlier one
            let ours = || steps.ours().into_iter().find(|p| p.eq_ignore_ascii_case(phone));
            let phone = present(phone).or_else(ours).ok_or_else(unknown)?;
            let r = steps.release(&phone, false, log);
            forget_released(stuck, steps);
            r
        }
        Action::Restore => {
            // asked here again, as the prompt can have been open for minutes: on Apple's driver it is a network adapter at once
            if steps.ours_plugged_in().map_err(|e| Error::new(Code::UsbSwitchFailed, e))? {
                return Err(Error::new(Code::PhoneInUse, "an iPhone is plugged in, and Windows could use its internet connection as soon as our driver is gone").user("Unplug the iPhone, then try again"));
            }
            let r = steps.restore(log);
            forget_released(stuck, steps);
            r
        }
        Action::AllowWireless => steps.allow_wireless(),
        Action::RemoveWireless => steps.remove_wireless(),
    }
}

/// Drops the phones that are off our driver, going by Windows and not by what a call said.
fn forget_released(stuck: &mut BTreeSet<String>, steps: &dyn Steps) {
    let ours = steps.ours();
    stuck.retain(|b| ours.iter().any(|o| o.eq_ignore_ascii_case(b)));
}

struct Session {
    writer: Writer,
    reader: Reader,
    pipe: Arc<Pipe>,
    next: u64,
}

impl Session {
    fn open(token: &str, process: Owned, wait: Duration) -> Result<Session, String> {
        let until = Instant::now() + wait;
        let pipe = loop {
            match Pipe::open(&pipe_name(token)) {
                Ok(p) => break Arc::new(p),
                Err(OpenError::Missing | OpenError::Busy) => {}
                Err(OpenError::Other(e)) => return Err(e),
            }
            if win::wait_exit(&process, Some(Duration::from_millis(20))) {
                return Err("the admin helper ended early".into());
            }
            if Instant::now() > until {
                return Err("the admin helper did not answer".into());
            }
        };
        if pipe.server_pid() != win::pid_of(&process) {
            return Err("something else answers in place of the admin helper".into());
        }
        let mut s = Session { reader: Reader::new(pipe.clone())?, writer: Writer::new(pipe.clone())?, pipe, next: 0 };
        s.ask(Action::Ping)?.map(|_| s).map_err(|e| e.detail)
    }

    /// The outer error: the helper is gone.
    fn ask(&mut self, action: Action) -> Result<proto::Result<String>, String> {
        self.next += 1;
        self.writer.send(&Request { id: self.next, action }).map_err(|e| e.to_string())?;
        loop {
            let r: Reply = self.reader.next(Some(STEP)).map_err(|e| e.to_string())?;
            if r.id == self.next {
                r.log.iter().for_each(|l| tracing::info!("driver: {l}"));
                return Ok(r.result);
            }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.pipe.close();
    }
}

/// Where the one prompt of this observer stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admin {
    /// The next driver change shows Windows' prompt: tell the user first.
    WillAsk,
    /// Granted: later changes are silent.
    Granted,
    /// Declined, or the helper died. Nothing asks again until [`Helper::agree`].
    Declined,
}

enum State {
    Idle,
    Running(Box<Session>),
    Declined,
}

/// Starts the helper process elevated. `Ok(None)`: the user said no.
type Launch = Box<dyn Fn(&[String]) -> Result<Option<Owned>, String> + Send + Sync>;

/// The observer's side. Methods block, for the prompt and for the switch, and run one at a time.
pub struct Helper {
    launch: Launch,
    state: Mutex<State>,
    /// `state` as an [`Admin`], readable while a switch holds the lock.
    seen: Mutex<Admin>,
}

impl Default for Helper {
    fn default() -> Helper {
        Helper::new()
    }
}

impl Helper {
    /// Starts nothing yet.
    pub fn new() -> Helper {
        Helper::with(Box::new(|args| {
            if !elevate::can_elevate(elevate::uac_enabled(), elevate::is_elevated()) {
                return Err("User Account Control is off, so Windows can't ask for permission".into());
            }
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            Ok(elevate::start_elevated(&exe, args)?.map(Owned))
        }))
    }

    fn with(launch: Launch) -> Helper {
        Helper { launch, state: Mutex::new(State::Idle), seen: Mutex::new(Admin::WillAsk) }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Never waits, not even for a switch under way.
    pub fn admin(&self) -> Admin {
        *self.seen.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set(&self, state: &mut State, to: State) {
        let seen = match to {
            State::Idle => Admin::WillAsk,
            State::Running(_) => Admin::Granted,
            State::Declined => Admin::Declined,
        };
        *state = to;
        *self.seen.lock().unwrap_or_else(|e| e.into_inner()) = seen;
    }

    /// The user agreed to be asked (again).
    pub fn agree(&self) {
        let mut s = self.lock();
        if matches!(*s, State::Declined) {
            self.set(&mut s, State::Idle);
        }
    }

    /// Puts one iPhone on our driver. `phone`: its PnP instance id. `phone_in_use` when another
    /// plugged-in iPhone is on it already: csmuxd serves one.
    pub fn bind(&self, phone: &str) -> proto::Result<()> {
        // the switch stops Apple's process. When it fails, the phone is back with Apple's driver and needs it
        self.ask(Action::Bind { phone: phone.into() }).map(|_| ()).inspect_err(|_| start_usbmux())
    }

    /// Gives one iPhone back to Apple's driver; ours stays staged for the next bind.
    /// The answer says when a phone will only be back at its next connection.
    pub fn release(&self, phone: &str) -> proto::Result<String> {
        let r = self.ask(Action::Release { phone: phone.into() });
        start_usbmux();
        r
    }

    /// Undoes everything setup ever changed, certificate and firewall rule included. An error
    /// means something is left; it stays on record, so another try can finish.
    pub fn restore(&self) -> proto::Result<String> {
        let r = self.ask(Action::Restore);
        start_usbmux();
        r
    }

    /// Lets phones on private networks reach this exe through Windows Firewall.
    pub fn allow_wireless(&self) -> proto::Result<()> {
        self.ask(Action::AllowWireless).map(|_| ())
    }

    pub fn remove_wireless(&self) -> proto::Result<()> {
        self.ask(Action::RemoveWireless).map(|_| ())
    }

    /// For exits. A switch stopped Apple's process, and other iPhones and iPads need it.
    pub fn apple_back(&self) {
        if self.admin() == Admin::Granted {
            start_usbmux();
        }
    }

    fn ask(&self, action: Action) -> proto::Result<String> {
        let mut state = self.lock();
        if matches!(*state, State::Idle) {
            let token = win::random_token();
            let args = [VERB.to_string(), std::process::id().to_string(), token.clone()];
            let started = (self.launch)(&args).map(|p| p.map(|p| Session::open(&token, p, Duration::from_secs(30))));
            match started {
                Ok(Some(Ok(s))) => self.set(&mut state, State::Running(Box::new(s))),
                Ok(None) => self.set(&mut state, State::Declined),
                Ok(Some(Err(e))) | Err(e) => {
                    self.set(&mut state, State::Declined);
                    return Err(Error::new(Code::AdminRequired, format!("the admin helper could not start: {e}")));
                }
            }
        }
        let State::Running(s) = &mut *state else {
            return Err(Error::new(Code::AdminRequired, "This needs the user's permission in Windows, and it was declined.")
                .user("Agree to Windows' permission prompt when it comes up again. It lets iphone-mcp switch this iPhone's USB driver and, for wireless, add one firewall rule; nothing else."));
        };
        match s.ask(action) {
            Ok(r) => r,
            Err(e) => {
                // a second prompt out of nowhere would be worse than asking first
                self.set(&mut state, State::Declined);
                Err(Error::new(Code::UsbSwitchFailed, format!("the admin helper stopped: {e}")))
            }
        }
    }
}

/// Apple's own process, started as the user and never elevated, so iTunes and the Apple Devices
/// app see the phone again.
fn start_usbmux() {
    // tests make actions fail, and must not start the real one
    if !cfg!(test)
        && !winbase::instance::active()
        && !apple::service_installed()
        && let Err(e) = apple::start_store_usbmux()
    {
        tracing::info!("Apple's usbmux not started: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    const PHONE: &str = r"USB\VID_05AC&PID_12A8\000081100000000000000002";

    /// A phone nobody plugged in, which a message may still name.
    const AWAY: &str = r"USB\VID_05AC&PID_12A8\0000AWAYAWAYAWAY9999";

    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<Vec<String>>>, Arc<Mutex<Option<bool>>>, Arc<std::sync::atomic::AtomicBool>);

    impl Fake {
        fn note(&self, s: String) {
            self.0.lock().unwrap().push(s);
        }
        fn taken(&self) -> Vec<String> {
            self.0.lock().unwrap().clone()
        }
    }

    impl Steps for Fake {
        fn present(&self) -> Vec<String> {
            vec![PHONE.into()]
        }
        fn known(&self) -> Vec<String> {
            vec![PHONE.into(), AWAY.into()]
        }
        fn ours(&self) -> Vec<String> {
            // None: binds work. Some(stuck): they fail, and the phone is stuck on our driver or not
            match *self.1.lock().unwrap() {
                None => vec![PHONE.into()],
                Some(stuck) => if stuck && self.taken().iter().any(|l| l.starts_with("bind")) { vec![PHONE.into()] } else { vec![] },
            }
        }
        fn ours_plugged_in(&self) -> Result<bool, String> {
            if self.2.load(SeqCst) { Err("the device list can't be read".into()) } else { Ok(self.ours().contains(&PHONE.into())) }
        }
        fn bind(&self, p: &str, log: &Log) -> proto::Result<String> {
            log.line(format!("binding {p}"));
            self.note(format!("bind {p}"));
            match *self.1.lock().unwrap() {
                None => Ok(String::new()),
                Some(_) => Err(Error::new(Code::UsbSwitchFailed, format!("{AWAY} is in the way"))),
            }
        }
        fn release(&self, p: &str, ending: bool, _: &Log) -> proto::Result<String> {
            self.note(format!("release {p} {ending}"));
            Ok(format!("{p} is back"))
        }
        fn restore(&self, _: &Log) -> proto::Result<String> {
            self.note("restore".into());
            Err(Error::new(Code::UsbSwitchFailed, "no"))
        }
        fn allow_wireless(&self) -> proto::Result<String> {
            self.note("allow".into());
            Ok(String::new())
        }
        fn remove_wireless(&self) -> proto::Result<String> {
            self.note("remove".into());
            Ok(String::new())
        }
    }

    fn me() -> Owned {
        win::open_process(std::process::id()).unwrap()
    }

    /// The helper as a thread of this process: the same exe, pid and logon session.
    fn helper(fake: &Fake, prompts: &Arc<AtomicUsize>) -> Helper {
        let (fake, prompts) = (fake.clone(), prompts.clone());
        Helper::with(Box::new(move |args| {
            prompts.fetch_add(1, SeqCst);
            assert_eq!(args[0], VERB);
            let (args, fake) = (args[1..].to_vec(), fake.clone());
            std::thread::spawn(move || serve(&args, &fake, Duration::from_secs(5)));
            Ok(Some(me()))
        }))
    }


    #[test]
    fn one_prompt_serves_the_session_and_the_end_leaves_the_phone_on_our_driver() {
        let (fake, prompts) = (Fake::default(), Arc::default());
        let h = helper(&fake, &prompts);
        assert_eq!(h.admin(), Admin::WillAsk);
        h.bind(&PHONE.to_lowercase()).unwrap();
        assert_eq!(h.admin(), Admin::Granted);
        h.bind(PHONE).unwrap();
        // plugged in and on our driver: it would be a network adapter at once
        assert_eq!(h.restore().unwrap_err().code, Code::PhoneInUse);
        assert!(!fake.taken().contains(&"restore".into()));
        *fake.1.lock().unwrap() = Some(false);
        // nobody can tell whether it is plugged in
        fake.2.store(true, SeqCst);
        assert!(h.restore().unwrap_err().detail.contains("can't be read"));
        assert!(!fake.taken().contains(&"restore".into()));
        fake.2.store(false, SeqCst);
        assert_eq!(h.restore().unwrap_err().code, Code::UsbSwitchFailed);
        assert!(fake.taken().contains(&"restore".into()));
        *fake.1.lock().unwrap() = None;
        assert_eq!(h.admin(), Admin::Granted, "a failed step is not a lost helper");
        h.allow_wireless().unwrap();
        h.remove_wireless().unwrap();
        assert_eq!(h.release(PHONE).unwrap(), "iPhone ...0002 is back");
        h.bind(PHONE).unwrap();
        assert_eq!(prompts.load(SeqCst), 1);
        let before = fake.taken();
        drop(h);
        std::thread::sleep(Duration::from_millis(300));
        // a crash looks the same from here: the pipe closes
        assert_eq!(fake.taken(), before);
        assert!(before.last().unwrap().starts_with("bind"));
    }

    #[test]
    fn a_later_run_needs_no_prompt_and_can_still_give_the_phone_back() {
        let (fake, prompts) = (Fake::default(), Arc::default());
        // bound by a run before this one, and unplugged since
        let h = helper(&fake, &prompts);
        assert_eq!(prompts.load(SeqCst), 0, "nothing asks before something is changed");
        h.release(PHONE).unwrap();
        assert_eq!((prompts.load(SeqCst), fake.taken()), (1, vec![format!("release {PHONE} false")]));
    }

    #[test]
    fn a_failed_bind_is_given_back_later_only_if_the_phone_is_stuck() {
        for stuck in [true, false] {
            let (fake, prompts) = (Fake::default(), Arc::default());
            *fake.1.lock().unwrap() = Some(stuck);
            let h = helper(&fake, &prompts);
            // the serial of a phone that isn't plugged in stays private too
            assert_eq!(h.bind(PHONE).unwrap_err().detail, "iPhone ...9999 is in the way");
            drop(h);
            std::thread::sleep(Duration::from_millis(300));
            assert_eq!(fake.taken().iter().any(|l| *l == format!("release {PHONE} true")), stuck);
        }
    }

    #[test]
    fn an_undo_tries_everything_and_joins_what_failed() {
        let ok = || Ok("Everything was undone.".to_string());
        let no = |s: &str| Err(s.to_string());
        assert_eq!(join(ok(), Ok(()), true, Ok(())).unwrap(), "Everything was undone.");
        let note = join(ok(), no("COM"), false, Ok(())).unwrap();
        assert!(note.starts_with("Everything was undone. Windows Firewall isn't running"), "{note}");
        assert!(join(ok(), no("COM"), true, Ok(())).unwrap_err().detail.contains("COM"));
        let e = join(Err(Error::new(Code::UsbSwitchFailed, "cert").user("do")), no("COM"), true, no("dll")).unwrap_err();
        assert!(join(ok(), Ok(()), true, no("dll")).unwrap().contains("dll"), "it goes with the program's folder");
        assert!(["cert", "COM"].iter().all(|p| e.detail.contains(p)) && e.user_action.is_some());
    }

    #[test]
    fn only_a_present_iphone_is_touched() {
        let (fake, prompts) = (Fake::default(), Arc::default());
        let h = helper(&fake, &prompts);
        for bad in ["", r"USB\VID_05AC&PID_12A8\other", r"C:\x.inf", r"USB\VID_0B05&PID_190E\1"] {
            assert_eq!(h.bind(bad).unwrap_err().code, Code::NoPhone);
            assert!(h.release(bad).is_err());
        }
        assert!(fake.taken().is_empty());
    }

    #[test]
    fn declined_is_not_asked_again_until_the_user_agrees() {
        let prompts = Arc::new(AtomicUsize::new(0));
        let p = prompts.clone();
        let h = Helper::with(Box::new(move |_| {
            p.fetch_add(1, SeqCst);
            Ok(None)
        }));
        for _ in 0..3 {
            let e = h.bind(PHONE).unwrap_err();
            assert_eq!(e.code, Code::AdminRequired);
            assert!(e.user_action.is_some());
        }
        assert_eq!((prompts.load(SeqCst), h.admin()), (1, Admin::Declined));
        h.agree();
        let _ = h.bind(PHONE);
        assert_eq!(prompts.load(SeqCst), 2);
    }

    #[test]
    fn the_helper_refuses_strangers() {
        let token = win::random_token();
        let wait = Duration::from_millis(200);
        let args = |a: &str, b: &str| vec![a.to_string(), b.to_string()];
        let pid = std::process::id().to_string();
        assert!(serve(&args(&pid, "short"), &Fake::default(), wait).is_err());
        assert!(serve(&args("x", &token), &Fake::default(), wait).is_err());
        assert!(serve(&[], &Fake::default(), wait).is_err());
        // another program as the parent
        let mut other = std::process::Command::new("cmd").args(["/c", "pause"]).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).spawn().unwrap();
        let e = serve(&args(&other.id().to_string(), &token), &Fake::default(), wait).unwrap_err();
        let _ = other.kill();
        let _ = other.wait();
        assert!(e.contains("not started by"), "{e}");
        assert!(serve(&args(&pid, &token), &Fake::default(), wait).unwrap_err().contains("no client"));
    }

    #[test]
    fn only_the_fixed_actions_parse() {
        let ok = |s: &str| serde_json::from_str::<Request>(s).is_ok();
        assert!(ok(r#"{"id":1,"action":"restore"}"#) && ok(r#"{"id":1,"action":{"release":{"phone":"x"}}}"#));
        assert!(!ok(r#"{"id":1,"action":{"release":{"phone":"x","network_off":true}}}"#), "nobody changes the phone's network adapter");
        assert!(ok(r#"{"id":1,"action":{"bind":{"phone":"x"}}}"#));
        assert!(ok(r#"{"id":1,"action":"allow_wireless"}"#) && ok(r#"{"id":1,"action":"remove_wireless"}"#));
        for bad in [r#"{"id":1,"action":"run"}"#, r#"{"id":1,"action":{"allow_wireless":{"exe":"x"}}}"#, r#"{"id":1,"action":{"bind":{"phone":"x","inf":"y"}}}"#, r#"{"id":1,"action":"restore","path":"x"}"#] {
            assert!(!ok(bad), "{bad}");
        }
    }
}
