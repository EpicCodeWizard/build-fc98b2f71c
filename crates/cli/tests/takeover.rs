//! A version from before the new name still runs when this one starts. It is a copy of this test program under a made-up name, with
//! a pipe and a lock of that name, as the real one has them; the new one is the real exe as a test copy, which never uses a
//! phone.

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use pipe::win::{Single, random_token};
use pipe::{Answer, Client, ConnectError, Connection, Hello, Server, Service, Status};
use proto::wire::Call;

const COPY: &str = "IPHONE_MCP_INSTANCE";
const BEFORE: &str = "IPHONE_MCP_TEST_BEFORE";
const HOW: &str = "TAKEOVER_TEST_OLD";

struct Nothing;

impl Service for Nothing {
    fn call(&self, _: &Client, _: Call, _: &dyn Fn(f64, f64, String), _: &dyn Fn() -> bool) -> proto::Result<Answer> {
        Answer::json(&())
    }
    fn client_gone(&self, _: &Client) {}
    fn retire(&self) {}
    fn paused(&self, _: bool) {}
    fn status(&self) -> Status {
        Status::default()
    }
}

/// Not a test: what [`Old`] runs.
#[test]
#[ignore = "the version from before, started by the other tests"]
fn the_old_one() {
    let (Ok(how), Ok(name)) = (std::env::var(HOW), std::env::var(BEFORE)) else { return };
    // as the real one: whoever finds the lock taken leaves
    let Some(_lock) = Single::take(&winbase::instance::name(&format!(r"Local\{name}.observer"))).unwrap() else { std::process::exit(7) };
    let deaf = how == "deaf";
    let s = Server::open(&pipe::observer_pipe_of(&name).unwrap(), 1, move || {
        if !deaf {
            std::process::exit(0);
        }
    })
    .unwrap();
    s.set_service(std::sync::Arc::new(Nothing));
    std::thread::sleep(Duration::from_secs(120));
    std::process::exit(9);
}

struct Test {
    copy: String,
    before: String,
    dir: PathBuf,
    children: Vec<Child>,
}

impl Test {
    fn new() -> Test {
        let copy = random_token();
        let before = format!("before-{}", &copy[..8]);
        let dir = std::env::temp_dir().join(format!("iphone-mcp-takeover-{copy}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(std::env::current_exe().unwrap(), dir.join(format!("{before}.exe"))).unwrap();
        Test { copy, before, dir, children: Vec::new() }
    }

    fn command(&self, exe: PathBuf) -> Command {
        let mut c = Command::new(exe);
        c.env(COPY, &self.copy).env(BEFORE, &self.before).env("IPHONE_MCP_IDLE_MINUTES", "0.1").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        c
    }

    fn old(&mut self, how: &str) -> usize {
        let c = self.command(self.dir.join(format!("{}.exe", self.before))).env(HOW, how).args(["--exact", "the_old_one", "--ignored"]).spawn().unwrap();
        self.children.push(c);
        self.children.len() - 1
    }

    fn new_one(&mut self) -> usize {
        let c = self.command(env!("CARGO_BIN_EXE_iphone-mcp").into()).arg("observe").spawn().unwrap();
        self.children.push(c);
        self.children.len() - 1
    }

    fn pipe(&self, name: &str) -> String {
        format!("{}.{}", pipe::observer_pipe_of(name).unwrap(), self.copy)
    }

    fn answers(&self, name: &str) -> bool {
        !matches!(Connection::open(&self.pipe(name), &Hello { client: "test".into(), build: 0 }), Err(ConnectError::Missing))
    }

    #[track_caller]
    fn until(&self, what: &str, most: u64, f: impl Fn(&Test) -> bool) {
        let end = Instant::now() + Duration::from_secs(most);
        while !f(self) {
            assert!(Instant::now() < end, "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn ended(&mut self, i: usize, most: u64) -> Option<i32> {
        let end = Instant::now() + Duration::from_secs(most);
        loop {
            match self.children[i].try_wait().unwrap() {
                Some(s) => return s.code(),
                None if Instant::now() >= end => return None,
                None => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }

    /// The new one runs calls: it is past everything that comes before the phone.
    fn runs(&self) -> bool {
        let Ok(c) = Connection::open(&self.pipe(winbase::before::NAME), &Hello { client: "test".into(), build: 0 }) else { return false };
        c.call(Call::Phones(Default::default())).is_ok()
    }
}

impl Drop for Test {
    fn drop(&mut self) {
        for c in &mut self.children {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn the_old_one_ends_before_the_new_one_runs_and_cannot_come_back() {
    for how in ["listens", "deaf"] {
        let mut t = Test::new();
        let old = t.old(how);
        let name = t.before.clone();
        t.until("the old one is there", 20, |t| t.answers(&name));
        t.new_one();
        t.until("the new one runs", 90, |t| t.runs());
        // it ran only after the other had gone
        assert!(t.ended(old, 0).is_some(), "{how}: both run");
        // an old client starts the old version again
        let again = t.old(how);
        assert_eq!(t.ended(again, 20), Some(7), "{how}: it found its lock taken and left");
        assert!(!t.answers(&name) && t.runs(), "{how}");
    }
}

#[test]
fn a_stop_ends_the_old_one_too_and_holds() {
    let mut t = Test::new();
    let old = t.old("listens");
    let name = t.before.clone();
    t.until("the old one is there", 20, |t| t.answers(&name));
    let s = t.command(env!("CARGO_BIN_EXE_iphone-mcp").into()).arg("stop").status().unwrap();
    let mark = |n: &str| pipe::hold::marked(&format!(r"Software\{n}-off-{}", t.copy));
    let both = (mark(winbase::before::NAME), mark(&name));
    // this program's own copy doesn't start against it either
    let new = t.new_one();
    let code = t.ended(new, 20);
    pipe::hold::unmark(&format!(r"Software\{}-off-{}", winbase::before::NAME, t.copy));
    pipe::hold::unmark(&format!(r"Software\{name}-off-{}", t.copy));
    assert!(s.success() && both == (true, true) && code == Some(0), "{s:?} {both:?} {code:?}");
    assert!(t.ended(old, 5).is_some() && !t.answers(&name));
}

/// Somebody stopped the old version. The new one finds that word and does nothing: not even ending or starting anything.
#[test]
fn a_stop_said_to_the_old_one_keeps_the_new_one_off() {
    let mut t = Test::new();
    let mark = format!(r"Software\{}-off-{}", t.before, t.copy);
    pipe::hold::mark(&mark).unwrap();
    let new = t.new_one();
    let code = t.ended(new, 20);
    let still = pipe::hold::marked(&mark);
    pipe::hold::unmark(&mark);
    assert!(code == Some(0) && still, "{code:?}");
}

/// The real exe on made-up data, in a folder that only this test copy knows.
#[test]
fn the_data_of_the_old_one_moves_when_the_copy_has_a_folder_of_its_own() {
    let mut t = Test::new();
    let local = t.dir.join("local");
    let (old, new) = (local.join(&t.before), local.join(winbase::before::NAME));
    std::fs::create_dir_all(old.join("pair")).unwrap();
    std::fs::write(old.join("pair").join("x.txt"), "a").unwrap();
    std::fs::write(old.join("later.json"), "b").unwrap();
    let c = t.command(env!("CARGO_BIN_EXE_iphone-mcp").into()).env("LOCALAPPDATA", &local).arg("observe").spawn().unwrap();
    t.children.push(c);
    t.until("the new one runs", 90, |t| t.runs());
    assert!(!old.exists(), "{:?}", std::fs::read_dir(&old).map(|d| d.count()));
    assert_eq!((std::fs::read(new.join("pair").join("x.txt")).unwrap(), std::fs::read(new.join("later.json")).unwrap()), (b"a".to_vec(), b"b".to_vec()));
}

/// The command that says stop can take seconds on a busy PC before it tells the process. The process reads the word itself.
#[test]
fn a_stop_that_is_only_written_down_ends_it() {
    let mut t = Test::new();
    // not by its idle end, which is six seconds in the other tests
    let c = t.command(env!("CARGO_BIN_EXE_iphone-mcp").into()).arg("observe").env("IPHONE_MCP_IDLE_MINUTES", "30").spawn().unwrap();
    t.children.push(c);
    let new = t.children.len() - 1;
    t.until("the new one runs", 90, |t| t.runs());
    let mark = format!(r"Software\{}-off-{}", winbase::before::NAME, t.copy);
    pipe::hold::mark(&mark).unwrap();
    let code = t.ended(new, 20);
    pipe::hold::unmark(&mark);
    assert_eq!(code, Some(0));
}
