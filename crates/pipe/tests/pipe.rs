//! Real pipes and shared memory, a fake observer.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pipe::client::{ConnectError, Patience, Told};
use pipe::{Answer, Client, Connection, Event, Hello, News, Server, Service, Status, Watch, connect_or_start};
use proto::approve::{Act, Place, Question, Settled};
use proto::wire::{Call, Image};
use proto::{BatchArgs, Code, PhonesArgs, ScreenArgs};

#[derive(Default)]
struct Fake {
    gone: Mutex<Vec<String>>,
    cancelled: AtomicUsize,
    calls: AtomicUsize,
    stopping: AtomicUsize,
    finishing: AtomicUsize,
}

fn image(n: usize, fill: u8) -> Image<Arc<[u8]>> {
    Image { mime: "image/jpeg".into(), width: 1, height: 1, data: vec![fill; n].into() }
}

/// `phones` answers with the client's name; `screen` sends `diff` bytes of `diff as u8`; a batch
/// reports progress until cancelled; `diagnose` panics.
impl Service for Fake {
    fn call(&self, c: &Client, call: Call, progress: &dyn Fn(f64, f64, String), cancelled: &dyn Fn() -> bool) -> proto::Result<Answer> {
        self.calls.fetch_add(1, SeqCst);
        match call {
            Call::Phones(_) => Answer::json(&serde_json::json!({ "name": c.name, "pid": c.pid })),
            Call::Screen(a) => {
                let n = a.diff.unwrap_or(0) as usize;
                Ok(Answer { body: n.into(), images: vec![image(n, n as u8), image(n / 2, 1)] })
            }
            Call::Batch(_) => {
                for i in 0..2000 {
                    if cancelled() {
                        self.cancelled.fetch_add(1, SeqCst);
                        return Err(proto::Error::new(Code::Cancelled, "cancelled"));
                    }
                    progress(i as f64, 2000.0, String::new());
                    std::thread::sleep(Duration::from_millis(2));
                }
                Answer::json(&"done")
            }
            Call::Diagnose { .. } => panic!("on purpose"),
            _ => Err(proto::Error::new(Code::NoPhone, "no phone")),
        }
    }
    fn watch(&self) -> Option<Watch> {
        let (tx, news) = channel();
        let q = Question { id: 5, act: Act::Send, what: "Tap 'Send'".into(), to: None, text: None, app: None, phone: "p".into(), reason: None, client: "c".into(), asked: 1, until: 2 };
        tx.send(News::Open(vec![q])).unwrap();
        // the sender lives as long as the watch
        Some(Watch::new(news, tx))
    }
    fn answer(&self, _: &Client, id: u64, yes: bool, place: Place) -> Result<Settled, String> {
        if (id, yes, place) == (5, true, Place::Terminal) { Ok(Settled::Yes) } else { Err("over".into()) }
    }
    fn client_gone(&self, c: &Client) {
        self.gone.lock().unwrap().push(c.name.clone());
    }
    fn retire(&self) {}
    fn stopping(&self) {
        self.stopping.fetch_add(1, SeqCst);
    }
    fn finishing(&self) {
        self.finishing.fetch_add(1, SeqCst);
    }
    fn paused(&self, _: bool) {}
    fn status(&self) -> Status {
        Status::default()
    }
}

fn name() -> String {
    format!(r"\\.\pipe\iphone-mcp.test.{}", pipe::win::random_token())
}

fn hello(client: &str, build: u64) -> Hello {
    Hello { client: client.into(), build }
}

fn setup(name: &str, build: u64) -> (Server, Arc<Fake>, Arc<AtomicBool>) {
    let retired = Arc::new(AtomicBool::new(false));
    let r = retired.clone();
    let s = Server::open(name, build, move || r.store(true, SeqCst)).unwrap();
    let f = Arc::new(Fake::default());
    s.set_service(f.clone());
    (s, f, retired)
}

fn until(what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !f() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn screen(n: u64) -> Call {
    Call::Screen(ScreenArgs { diff: Some(n), ..ScreenArgs::default() })
}

#[test]
fn many_clients_calls_images_and_leaving() {
    let n = name();
    assert!(matches!(Connection::open(&n, &hello("a", 1)), Err(ConnectError::Missing)));
    let (s, f, _) = setup(&n, 1);
    let threads: Vec<_> = (0..6)
        .map(|t| {
            let n = n.clone();
            std::thread::spawn(move || {
                let c = Connection::open(&n, &hello(&format!("client {t}"), 1)).unwrap();
                let a = c.call(Call::Phones(PhonesArgs::default())).unwrap();
                assert_eq!(a.body["name"], format!("client {t}"));
                assert_eq!(a.body["pid"], std::process::id());
                for i in 0..60u64 {
                    // sizes that wrap the section several times over
                    let len = (i * 7919 + t * 131) * 17 % 5_000_000;
                    let a = c.call(screen(len)).unwrap();
                    assert_eq!((a.images[0].data.len(), a.images[1].data.len()), (len as usize, len as usize / 2));
                    assert!(a.images[0].data.iter().all(|b| *b == len as u8));
                    assert!(a.images[1].data.iter().all(|b| *b == 1));
                }
            })
        })
        .collect();
    threads.into_iter().for_each(|t| t.join().unwrap());
    until("every client is reported gone", || f.gone.lock().unwrap().len() == 6);
    until("nobody is left", || s.alone_for().is_some());
}

#[test]
fn overlapping_calls_share_one_connection() {
    let n = name();
    let (_s, _f, _) = setup(&n, 1);
    let c = Arc::new(Connection::open(&n, &hello("a", 1)).unwrap());
    let ts: Vec<_> = (0..8u64)
        .map(|t| {
            let c = c.clone();
            std::thread::spawn(move || {
                for i in 0..100 {
                    let len = 1000 + t * 997 + i;
                    assert!(c.call(screen(len)).unwrap().images[0].data.iter().all(|b| *b == len as u8));
                }
            })
        })
        .collect();
    ts.into_iter().for_each(|t| t.join().unwrap());
}

#[test]
fn progress_then_cancel() {
    let n = name();
    let (_s, f, _) = setup(&n, 1);
    let c = Connection::open(&n, &hello("a", 1)).unwrap();
    let (tx, rx) = channel();
    let id = c.start(Call::Batch(BatchArgs::default()), Box::new(move |e| drop(tx.send(e)))).unwrap();
    for want in 0..3 {
        assert!(matches!(rx.recv().unwrap(), Event::Progress { done, total: 2000.0, .. } if done == want as f64));
    }
    // another call runs meanwhile
    c.call(Call::Phones(PhonesArgs::default())).unwrap();
    c.cancel(id);
    let end = rx.iter().find(|e| !matches!(e, Event::Progress { .. }));
    assert!(matches!(end, Some(Event::Done(Err(e))) if e.code == Code::Cancelled));
    assert_eq!(f.cancelled.load(SeqCst), 1);
}

#[test]
fn a_client_that_dies_cancels_its_call_and_is_let_go_again_after_it() {
    let n = name();
    let (_s, f, _) = setup(&n, 1);
    let c = Connection::open(&n, &hello("a", 1)).unwrap();
    c.start(Call::Batch(BatchArgs::default()), Box::new(|_| ())).unwrap();
    until("the call runs", || f.calls.load(SeqCst) == 1);
    drop(c);
    until("cancelled", || f.cancelled.load(SeqCst) == 1);
    until("let go twice", || f.gone.lock().unwrap().len() == 2);
}

#[test]
fn a_panic_fails_one_call_and_releases_input() {
    let n = name();
    let (_s, f, _) = setup(&n, 1);
    let c = Connection::open(&n, &hello("a", 1)).unwrap();
    assert_eq!(c.call(Call::Diagnose { phone: None }).unwrap_err().code, Code::Internal);
    assert_eq!(f.gone.lock().unwrap().len(), 1);
    c.call(Call::Phones(PhonesArgs::default())).unwrap();
}

#[test]
fn too_many_bytes_is_an_error_not_a_hang() {
    let n = name();
    let (_s, _f, _) = setup(&n, 1);
    let c = Connection::open(&n, &hello("a", 1)).unwrap();
    assert_eq!(c.call(screen(60 << 20)).unwrap_err().code, Code::Internal);
    c.call(screen(100)).unwrap();
}

#[test]
fn calls_wait_for_the_service() {
    let n = name();
    let s = Server::open(&n, 1, || ()).unwrap();
    let c = Connection::open(&n, &hello("a", 1)).unwrap();
    let t = std::thread::spawn(move || c.call(Call::Phones(PhonesArgs::default())));
    std::thread::sleep(Duration::from_millis(50));
    s.set_service(Arc::new(Fake::default()));
    t.join().unwrap().unwrap();
}

#[test]
fn only_a_newer_or_equal_build_retires_after_the_running_call() {
    let n = name();
    let (_s, f, retired) = setup(&n, 5);
    let old = Connection::open(&n, &hello("old", 4)).unwrap();
    old.retire();
    old.call(Call::Phones(PhonesArgs::default())).unwrap();
    let id = old.start(Call::Batch(BatchArgs::default()), Box::new(|_| ())).unwrap();
    until("the batch runs", || f.calls.load(SeqCst) == 2);
    let new = Connection::open(&n, &hello("new", 6)).unwrap();
    new.retire();
    until("new calls are refused", || matches!(new.call(Call::Phones(PhonesArgs::default())), Err(e) if e.code == Code::ObserverUnavailable));
    assert!(!retired.load(SeqCst), "the batch still runs");
    old.cancel(id);
    until("retired", || retired.load(SeqCst));
}

/// The observer's process is this test's own, so it never exits: `end` says so, and what counts is what it asked for.
#[test]
fn stop_ends_a_running_call_at_once_and_its_client_gets_the_answer() {
    let n = name();
    let (_s, f, retired) = setup(&n, 5);
    let agent = Connection::open(&n, &hello("agent", 5)).unwrap();
    let (tx, rx) = channel();
    let sink = move |e: Event| {
        if !matches!(e, Event::Progress { .. }) {
            let _ = tx.send(e);
        }
    };
    agent.start(Call::Batch(BatchArgs::default()), Box::new(sink)).unwrap();
    until("the batch runs", || f.calls.load(SeqCst) == 1);
    // one that is older may not
    assert!(!Connection::open(&n, &hello("old", 4)).unwrap().end(Duration::ZERO, Duration::from_millis(200)));
    assert_eq!((f.cancelled.load(SeqCst), f.stopping.load(SeqCst)), (0, 0));
    let t = Instant::now();
    assert!(!Connection::open(&n, &hello("stop", u64::MAX)).unwrap().end(Duration::ZERO, Duration::from_millis(1)));
    // the batch would go on for 4 s
    let Ok(Event::Done(Err(e))) = rx.recv_timeout(Duration::from_secs(3)) else { panic!("no answer") };
    assert!(e.code == Code::Cancelled && t.elapsed() < Duration::from_secs(3));
    until("told to let go, once", || f.stopping.load(SeqCst) == 1);
    until("retired", || retired.load(SeqCst));
}

/// What an agent's side can send: it says nothing itself, so it lifts no pause.
#[test]
fn a_decision_is_read_again_before_the_next_call() {
    let n = name();
    let (s, f, _) = setup(&n, 5);
    let seen = Arc::new(AtomicUsize::new(0));
    let (c, f2) = (seen.clone(), f.clone());
    s.when_decided(move || {
        assert_eq!(f2.calls.load(SeqCst), 0);
        c.fetch_add(1, SeqCst);
    });
    assert!(Connection::open(&n, &hello("pause", 1)).unwrap().decided(Duration::from_secs(5)));
    assert_eq!((seen.load(SeqCst), f.calls.load(SeqCst)), (1, 0), "no call is needed for it: one can fail for its own reasons");
}

#[test]
fn a_decision_is_not_confirmed_before_anybody_heeds_it() {
    let n = name();
    let (s, ..) = setup(&n, 5);
    let c = Connection::open(&n, &hello("pause", 1)).unwrap();
    assert!(!c.decided(Duration::from_millis(300)), "nobody listens yet");
    std::thread::scope(|t| {
        let told = t.spawn(|| c.decided(Duration::from_secs(5)));
        std::thread::sleep(Duration::from_millis(100));
        s.when_decided(|| ());
        assert!(told.join().unwrap());
    });
}

/// Letting go can hang on Bluetooth.
#[test]
fn a_stop_is_heard_while_a_pause_hangs() {
    let n = name();
    let (s, f, retired) = setup(&n, 5);
    s.when_decided(|| std::thread::sleep(Duration::from_secs(3600)));
    let c = Connection::open(&n, &hello("pause", u64::MAX)).unwrap();
    assert!(!c.decided(Duration::from_millis(300)));
    // this process plays the observer, so it doesn't end
    assert!(!c.end(Duration::ZERO, Duration::from_millis(300)));
    until("let go", || f.stopping.load(SeqCst) == 1);
    until("retired", || retired.load(SeqCst));
}

#[test]
fn finish_waits_for_the_running_call_but_only_so_long() {
    let n = name();
    let (_s, f, retired) = setup(&n, 5);
    let agent = Connection::open(&n, &hello("agent", 5)).unwrap();
    agent.start(Call::Batch(BatchArgs::default()), Box::new(|_| ())).unwrap();
    until("the batch runs", || f.calls.load(SeqCst) == 1);
    let n2 = n.clone();
    let t = std::thread::spawn(move || Connection::open(&n2, &hello("uninstall", u64::MAX)).unwrap().end(Duration::from_millis(700), Duration::from_millis(1)));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!((f.cancelled.load(SeqCst), f.stopping.load(SeqCst)), (0, 0), "it may finish");
    t.join().unwrap();
    until("cut off", || f.cancelled.load(SeqCst) == 1 && f.stopping.load(SeqCst) == 1);
    until("retired", || retired.load(SeqCst));
}

#[test]
fn a_step_that_takes_too_long_is_cut_off() {
    let n = name();
    let (_s, f, retired) = setup(&n, 5);
    let agent = Connection::open(&n, &hello("agent", 5)).unwrap();
    agent.start(Call::Batch(BatchArgs::default()), Box::new(|_| ())).unwrap();
    until("the batch runs", || f.calls.load(SeqCst) == 1);
    let n2 = n.clone();
    // this process never exits, so it goes on to the cut
    std::thread::spawn(move || Connection::open(&n2, &hello("stop", u64::MAX)).unwrap().end_after_step(Duration::from_millis(1)));
    until("told", || f.finishing.load(SeqCst) == 1);
    assert_eq!((f.cancelled.load(SeqCst), f.stopping.load(SeqCst)), (0, 0), "the step may end");
    // this one never looks whether it may go on
    std::thread::sleep(pipe::client::STEP);
    until("cut off, or over", || *f.gone.lock().unwrap() == ["stop"] || f.stopping.load(SeqCst) == 1 || retired.load(SeqCst));
    until("retired", || retired.load(SeqCst));
    assert!(Connection::open(&n, &hello("late", 5)).unwrap().call(Call::Phones(PhonesArgs::default())).is_err(), "nothing new begins");
}

/// However many programs are connected, the user's word gets through.
#[test]
fn stop_and_pause_are_heard_when_every_place_is_taken() {
    let n = name();
    let (s, f, retired) = setup(&n, 1);
    let heeded = Arc::new(AtomicUsize::new(0));
    let h = heeded.clone();
    s.when_decided(move || drop(h.fetch_add(1, SeqCst)));
    let all: Vec<_> = (0..64).map(|i| Connection::open(&n, &hello(&format!("c{i}"), 1)).unwrap_or_else(|e| panic!("{i}: {e:?}"))).collect();
    until("all are in", || s.clients().len() == 64);
    let (tx, rx) = channel();
    all[0].start(Call::Batch(BatchArgs::default()), Box::new(move |e| drop(tx.send(matches!(e, Event::Done(_) | Event::Lost))))).unwrap();
    until("it runs", || f.calls.load(SeqCst) == 1);
    let user = Connection::open(&n, &hello("stop", u64::MAX)).unwrap();
    // it is no way round the limit
    assert_eq!(user.call(Call::Phones(PhonesArgs::default())).map(|a| a.body).unwrap_err().code, Code::ObserverUnavailable);
    assert_eq!((f.calls.load(SeqCst), s.clients().len()), (1, 64));
    assert!(user.decided(Duration::from_secs(5)) && heeded.load(SeqCst) == 1);
    // the process that would have to end is this one
    user.end(Duration::ZERO, Duration::from_millis(1));
    until("everything is let go of", || f.stopping.load(SeqCst) == 1 && f.cancelled.load(SeqCst) == 1);
    until("the batch ended", || rx.try_iter().any(|over| over));
    until("it leaves", || retired.load(SeqCst));
}

#[test]
fn junk_on_the_pipe_only_costs_that_client() {
    let n = name();
    let (_s, _f, _) = setup(&n, 1);
    for junk in [&b"\xff\xff\xff\xffgarbage"[..], b"\x02\0\0\0{}", b"\0\0\0\0", b"\x05\0\0\0\"a\"  "] {
        let p = pipe::win::Pipe::open(&n).unwrap();
        let ev = pipe::win::Event::new().unwrap();
        p.write_all(&ev, junk, None).unwrap();
        let mut b = [0; 16];
        assert!(p.read(&ev, &mut b, Some(Duration::from_secs(3))).is_err());
    }
    Connection::open(&n, &hello("a", 1)).unwrap().call(Call::Phones(PhonesArgs::default())).unwrap();
}

/// Eight shims at once; "starting" takes the mutex as the real observer does.
#[test]
fn racing_starts_leave_one_observer() {
    let n = name();
    let mutex = format!(r"Local\iphone-mcp.test.{}", pipe::win::random_token());
    let up = Arc::new(Mutex::new(Vec::new()));
    let ts: Vec<_> = (0..8)
        .map(|i| {
            let (n, mutex, up) = (n.clone(), mutex.clone(), up.clone());
            std::thread::spawn(move || {
                let start = || {
                    let (n, mutex, up) = (n.clone(), mutex.clone(), up.clone());
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(30));
                        if let Some(m) = pipe::win::Single::take(&mutex).unwrap() {
                            let s = Server::open(&n, 1, || ()).unwrap();
                            s.set_service(Arc::new(Fake::default()));
                            up.lock().unwrap().push((m, s));
                        }
                    });
                    Ok(())
                };
                let c = connect_or_start(&n, &hello(&format!("{i}"), 1), Patience::default(), &start).unwrap();
                c.call(Call::Phones(PhonesArgs::default())).unwrap();
            })
        })
        .collect();
    ts.into_iter().for_each(|t| t.join().unwrap());
    assert_eq!(up.lock().unwrap().len(), 1);
}

#[test]
fn a_start_that_never_answers_is_tried_twice() {
    let tries = AtomicUsize::new(0);
    let p = Patience { start: Duration::from_millis(60), retire: Duration::from_millis(60) };
    let r = connect_or_start(&name(), &hello("a", 1), p, &|| {
        tries.fetch_add(1, SeqCst);
        Ok(())
    });
    assert_eq!(r.err().unwrap().code, Code::ObserverUnavailable);
    assert_eq!(tries.load(SeqCst), 2);
}

#[test]
fn questions_are_told_and_answers_come_back() {
    let n = name();
    let (_s, _f, _) = setup(&n, 1);
    let c = Connection::open(&n, &hello("terminal", 1)).unwrap();
    let told = c.questions(true).unwrap();
    let next = || told.recv_timeout(Duration::from_secs(5)).unwrap();
    let Told::Open(open) = next() else { panic!() };
    assert_eq!((open.len(), open[0].id, open[0].what.as_str()), (1, 5, "Tap 'Send'"));
    c.answer(6, true, Place::Terminal).unwrap();
    assert_eq!(next(), Told::NotTaken { id: 6, why: "over".into() });
    c.answer(5, true, Place::Terminal).unwrap();
    assert_eq!(next(), Told::Settled { id: 5, how: Settled::Yes, by: Some(Place::Terminal) });
    // calls go on beside it
    assert!(c.call(Call::Phones(PhonesArgs::default())).is_ok());
}
