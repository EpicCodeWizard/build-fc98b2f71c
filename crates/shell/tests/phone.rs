//! What is typed reaches a simulated iPhone through the real pipe and the real observer.

#[path = "../../observer/tests/common/mod.rs"]
mod common;

use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use common::{eventually, quick, rig_with};
use pipe::{Server, Service};
use proto::wire::Call;
use proto::{Detail, ScreenArgs};
use shell::edit::Look;
use shell::grammar::read;
use shell::link::{Link, press_ctrl_c};
use shell::run::Person;
use testkit::Place;

struct Desk {
    rig: common::Rig,
    pipe: String,
    _server: Server,
}

/// Ctrl+C is one for the whole process, so these run one after another.
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn desk() -> Desk {
    let rig = rig_with(testkit::Config::default(), quick());
    let pipe = format!("{}.{}", pipe::observer_pipe().unwrap(), pipe::win::random_token());
    let server = Server::open(&pipe, 1, || ()).unwrap();
    server.set_service(rig.obs.clone());
    Desk { rig, pipe, _server: server }
}

impl Desk {
    fn person(&self) -> Person {
        let link = Link::new(self.pipe.clone(), 1, "iphone-mcp do", || panic!("there is one already"));
        Person { link, look: Look { colour: false }, real: false, json: false, columns: 100, phone: None }
    }
}

fn run(p: &mut Person, line: &str) -> i32 {
    p.steps(&read(line).unwrap_or_else(|e| panic!("{line}: {}", e.why)))
}

#[test]
fn lines_do_what_they_say() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let d = desk();
    let mut p = d.person();
    // each page is told by a row that only it has
    assert_eq!(run(&mut p, "open Settings; tap General; wait for \"Software Update\"; assert gone=\"Airplane Mode\""), 0);
    assert_eq!(d.rig.stack().last(), Some(&"General"));
    assert_eq!(run(&mut p, "tap(\"About\")\nwait_for(\"Serial Number\")"), 0);
    assert_eq!(d.rig.stack().last(), Some(&"About"));
    // it stops at the first that fails, and says so by its code
    let before = d.rig.sim.inputs();
    assert_eq!(run(&mut p, "tap \"No such thing\"; home"), 1);
    assert_eq!((d.rig.sim.inputs(), d.rig.sim.ui(|u| u.place.clone())), (before, Place::App("Settings".into())));
    assert_eq!(run(&mut p, "screen; info; apps match=note; phones"), 0);
}

/// All of it is checked first: a mistake at the end sends nothing of the beginning.
#[test]
fn a_mistake_at_the_end_sends_nothing() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let d = desk();
    let before = d.rig.sim.inputs();
    assert!(read("open Settings; tapp General").is_err());
    // understood, but refused by the tools
    assert_eq!(run(&mut d.person(), "open Settings; tap nth=2"), 2);
    assert_eq!(d.rig.sim.inputs(), before);
}

#[test]
fn pause_a_locked_phone_and_another_user_are_told_apart() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let d = desk();
    let other = common::client(77, "claude-code");
    d.rig.obs.call(&other, common::batch(serde_json::json!([{ "do": "home" }]), "none"), &|_, _, _| {}, &|| false).unwrap();
    let before = d.rig.sim.inputs();
    assert_eq!(run(&mut d.person(), "home"), 3, "claude-code has it");
    assert_eq!(run(&mut d.person(), "screen"), 0, "looking takes it from nobody");
    d.rig.obs.client_gone(&other);
    d.rig.obs.paused(true);
    assert_eq!(run(&mut d.person(), "home"), 4);
    d.rig.obs.paused(false);
    d.rig.sim.ui(|u| u.lock());
    assert_eq!(run(&mut d.person(), "home"), 3);
    assert_eq!(run(&mut d.person(), "screen"), 3);
    assert_eq!(d.rig.sim.inputs(), before);
}

/// Without a terminal, as a script uses it: a phone that needs its user is not a phone that is set up.
#[test]
fn what_is_not_finished_does_not_end_with_0() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let d = desk();
    // it says that it isn't locked, whatever it was told
    d.rig.sim.ui(|u| u.says_locked = Some(Some(false)));
    let before = d.rig.sim.inputs();
    assert_eq!(run(&mut d.person(), "sleep; home"), 1);
    assert_eq!((d.rig.sim.inputs(), d.rig.sim.calls()), (before, vec!["sleep".to_string()]));
    d.rig.pc.links.lock().unwrap().clear();
    d.rig.pc.bonds.lock().unwrap().clear();
    assert_eq!(run(&mut d.person(), "setup; home"), 3);
    assert_eq!(run(&mut d.person(), "setup status"), 0);
}

/// A program can't say the user's yes, whether it leaves it out or writes it.
#[test]
fn without_a_terminal_nobody_can_agree() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let d = desk();
    let before = d.rig.sim.calls().len();
    for l in ["restart", "restart confirm=yes", "delete /DCIM/1.jpg confirm=yes", "restart(confirm=True)"] {
        assert_eq!(run(&mut d.person(), l), 5, "{l}");
    }
    assert!(d.rig.sim.calls()[before..].iter().all(|c| !c.contains("reboot") && !c.contains("delete")), "{:?}", d.rig.sim.calls());
}

/// The finger is up at once, not at the end of the stroke, and the phone is free for the next one.
#[test]
fn ctrl_c_lets_go_in_the_middle() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    for line in ["press General; wait 8s; release", "open Settings; scroll_to \"Not there at all\"", "swipe up amount=0.9; swipe down amount=0.9; swipe up amount=0.9; swipe down amount=0.9; swipe up amount=0.9"] {
        let d = desk();
        run(&mut d.person(), "open Settings");
        let before = d.rig.sim.inputs();
        let (sim, mut p, line_) = (d.rig.sim.clone(), d.person(), line);
        let t = std::thread::spawn(move || (run(&mut p, line_), Instant::now()));
        // a finger is down, or the wheel turns
        let end = Instant::now() + Duration::from_secs(60);
        while !((sim.held() || line.contains("scroll_to")) && sim.inputs() > before) {
            assert!(Instant::now() < end && !t.is_finished(), "{line}: nothing was held");
            std::thread::sleep(Duration::from_millis(1));
        }
        let at = Instant::now();
        press_ctrl_c();
        let (code, back) = t.join().unwrap();
        assert_eq!(code, 130, "{line}");
        println!("{line}: back after {:?}", back.duration_since(at));
        assert!(back.duration_since(at) < Duration::from_secs(1), "{line}: {:?}", back.duration_since(at));
        let up = Instant::now();
        assert!(eventually(|| !sim.held()), "{line}");
        println!("{line}: let go of {:?} later", up.elapsed());
        assert!(up.elapsed() < Duration::from_secs(2), "{line}");
        // nothing comes after it, and nobody has the phone
        assert!(eventually(|| d.rig.obs.status().phones.iter().all(|p| p.controlled_by.is_none())));
        std::thread::sleep(Duration::from_millis(500));
        let still = sim.inputs();
        std::thread::sleep(Duration::from_millis(700));
        assert!(sim.inputs() == still && !sim.held(), "{line}");
        assert_eq!(run(&mut d.person(), "home"), 0, "{line}: the next one can go on");
    }
}

/// What the prompt proposes is what this phone has and shows.
#[test]
fn proposals_come_from_the_phone() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let d = desk();
    let mut p = d.person();
    assert_eq!(run(&mut p, "open Settings"), 0);
    let look = Call::Screen(ScreenArgs { detail: Some(Detail::Text), boxes: true, ..ScreenArgs::default() });
    let inputs = d.rig.sim.inputs();
    let labels = shell::labels_of(p.link.quietly(look.clone()).unwrap().recv().unwrap().unwrap().body);
    let apps = shell::names_of(&p.link.quietly(shell::all_apps(None)).unwrap().recv().unwrap().unwrap().body);
    let known = shell::complete::Known { apps, labels, phones: Vec::new() };
    let first = |l: &str| shell::complete::proposals(l, &known).into_iter().next().map(|p| p.shown).unwrap_or_default();
    assert_eq!((&*first("tap blue"), &*first("open set")), ("Bluetooth", "Settings"), "{known:?}");
    // looking isn't touching
    assert_eq!(d.rig.sim.inputs(), inputs);
    d.rig.sim.ui(|u| u.lock());
    assert!(p.link.quietly(look).unwrap().recv().unwrap().is_err(), "nothing of a locked phone");
    assert_eq!(d.rig.pc.switches.load(Relaxed), 0);
}

#[test]
fn a_picture_goes_into_the_file() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let d = desk();
    let dir = std::env::temp_dir().join(format!("shell-look-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("mein Bild.jpg");
    assert_eq!(run(&mut d.person(), &format!("open Settings; picture {}", f.display())), 0);
    let b = std::fs::read(&f).unwrap();
    assert!(b.starts_with(&[0xff, 0xd8]) && b.len() > 5000, "{}", b.len());
    std::fs::remove_dir_all(&dir).unwrap();
}
