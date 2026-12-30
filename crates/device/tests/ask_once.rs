//! At most one Trust question, whoever asks it, and a log that tells who did and why.

mod mock;

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use device::{Asked, Pairing, Phone};
use mock::UDID;

static LOG: Mutex<Vec<u8>> = Mutex::new(Vec::new());
struct Log;
impl std::io::Write for Log {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        LOG.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// One test at a time: they share the log. Checks at the end that no secret got into it.
struct Turn(#[allow(dead_code)] MutexGuard<'static, ()>);

fn turn() -> Turn {
    static ONE: Mutex<()> = Mutex::new(());
    let g = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let _ = tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).with_ansi(false).with_writer(|| Log).try_init();
    LOG.lock().unwrap().clear();
    Turn(g)
}

impl Drop for Turn {
    fn drop(&mut self) {
        for secret in ["PRIVATE KEY", "CERTIFICATE", "HostID", "EscrowBag", "APPLE", "KNOWN-HOST", "BUID", UDID] {
            assert!(!log().contains(secret) || std::thread::panicking(), "{secret} was logged");
        }
    }
}

fn log() -> String {
    String::from_utf8_lossy(&LOG.lock().unwrap()).into_owned()
}

const ASKED: &str = "trust: asking the phone to trust this PC";
const APPLES: &str = "Apple's service was running";
const OPEN: &str = "a question was already open";

/// A phone that trusts nobody yet, with its screen on.
fn fresh() -> Arc<mock::Phone> {
    let m = mock::phone();
    m.records.0.lock().unwrap().clear();
    m.trusts.lock().unwrap().clear();
    m.screen.lock().unwrap().on = true;
    m
}

fn until(what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(90);
    while !f() {
        assert!(Instant::now() < end, "{what}\n{}", log());
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn becomes(p: &Phone, want: Pairing) {
    until(&format!("{want:?}"), || p.pair(Duration::from_millis(50)).is_ok_and(|r| r == want));
}

/// An unplugged phone takes its question down; one that only comes back as new may keep it.
fn unplug(m: &mock::Phone) {
    m.screen.lock().unwrap().open = None;
    m.unplug();
}

#[test]
fn apples_question_is_enough() {
    let _t = turn();
    let m = fresh();
    let p = m.mux().apple(Duration::from_secs(60)).phone(UDID);
    m.apple_asks();
    assert_eq!(p.pair(Duration::from_millis(200)).unwrap(), Pairing::Apple);
    m.tap(true);
    m.records.0.lock().unwrap().push(mock::record("APPLE"));
    assert_eq!(p.pair(Duration::from_secs(10)).unwrap(), Pairing::Paired);
    assert_eq!((m.shown(), m.askers().len()), (1, 0));
    assert!(p.trusted().unwrap());
    assert!(log().contains(APPLES) && !log().contains(ASKED), "{}", log());
}

#[test]
fn a_record_that_changes_is_taken() {
    let _t = turn();
    let m = fresh();
    // from before the phone's trust was reset
    m.records.0.lock().unwrap().push(mock::record("OLD"));
    let p = m.mux().apple(Duration::from_secs(60)).phone(UDID);
    assert_eq!(p.pair(Duration::from_millis(700)).unwrap(), Pairing::Apple);
    m.apple_asks();
    m.tap(true);
    m.records.0.lock().unwrap()[0] = mock::record("APPLE");
    assert_eq!(p.pair(Duration::from_secs(10)).unwrap(), Pairing::Paired);
    assert_eq!(m.askers().len(), 0);
}

#[test]
fn we_ask_once_when_apples_software_does_not() {
    let _t = turn();
    let m = fresh();
    let p = m.mux().apple(Duration::from_secs(2)).phone(UDID);
    let t = Instant::now();
    assert_eq!(p.pair(Duration::from_millis(100)).unwrap(), Pairing::Apple);
    becomes(&p, Pairing::Pending);
    until("a question", || m.shown() == 1);
    assert!(t.elapsed() >= Duration::from_secs(2));
    m.tap(true);
    assert_eq!(p.pair(Duration::from_secs(20)).unwrap(), Pairing::Paired);
    assert_eq!((m.shown(), m.askers().len()), (1, 1));
    let l = log();
    assert!(l.find(APPLES).unwrap() < l.find(ASKED).unwrap() && l.contains("no pair record of Apple's"), "{l}");
    assert_eq!(l.matches(ASKED).count(), 1);
}

#[test]
fn apples_question_may_still_be_open_when_our_patience_ends() {
    let _t = turn();
    let m = fresh();
    let p = m.mux().apple(Duration::from_secs(1)).phone(UDID);
    m.apple_asks();
    until("our request", || {
        p.pair(Duration::from_millis(50)).unwrap();
        m.askers().len() == 1
    });
    // the user is slow, and Apple's software takes a moment to write its record
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(p.pair(Duration::from_millis(50)).unwrap(), Pairing::Pending);
    assert_eq!(m.tap(true), "APPLE");
    std::thread::sleep(Duration::from_millis(300));
    m.records.0.lock().unwrap().push(mock::record("APPLE"));
    assert_eq!(p.pair(Duration::from_secs(10)).unwrap(), Pairing::Paired);
    assert_eq!(m.shown(), 1);
    assert!(log().contains(OPEN), "{}", log());
}

#[test]
fn without_apples_software_we_ask_once() {
    let _t = turn();
    let m = fresh();
    let p = m.mux().phone(UDID);
    until("a question", || {
        assert_ne!(p.pair(Duration::from_millis(50)).unwrap(), Pairing::Apple);
        m.shown() == 1
    });
    m.tap(true);
    assert_eq!(p.pair(Duration::from_secs(10)).unwrap(), Pairing::Paired);
    assert_eq!((m.shown(), m.askers().len()), (1, 1));
    assert!(log().contains(ASKED) && !log().contains(APPLES), "{}", log());
}

#[test]
fn apples_record_is_noticed_while_our_question_is_open() {
    let _t = turn();
    let m = fresh();
    let p = m.mux().phone(UDID);
    until("a question", || {
        p.pair(Duration::from_millis(50)).unwrap();
        m.shown() == 1
    });
    m.trusts.lock().unwrap().insert("APPLE".into());
    m.records.0.lock().unwrap().push(mock::record("APPLE"));
    assert_eq!(p.pair(Duration::from_secs(10)).unwrap(), Pairing::Paired);
    assert_eq!(m.askers().len(), 1);
}

#[test]
fn bad_records_break_nothing() {
    let _t = turn();
    let m = fresh();
    m.trusts.lock().unwrap().extend(["NO-TLS", "ODD-KEY", "APPLE"].map(String::from));
    let good = mock::record("APPLE");
    let bad = [vec![], b"junk".to_vec(), good[..good.len() / 2].to_vec(), mock::record("OTHER-PHONE"), mock::record("NO-TLS"), mock::mismatched("ODD-KEY")];
    for b in &bad {
        *m.records.0.lock().unwrap() = vec![b.clone()];
        assert!(!m.mux().phone(UDID).trusted().unwrap());
        // nor do they hide a good one
        m.records.0.lock().unwrap().push(good.clone());
        assert!(m.mux().phone(UDID).trusted().unwrap());
    }
    *m.records.0.lock().unwrap() = bad.to_vec();
    let p = m.mux().apple(Duration::from_secs(60)).phone(UDID);
    assert_eq!(p.pair(Duration::from_millis(1500)).unwrap(), Pairing::Apple);
    // the one that was half written is complete
    m.records.0.lock().unwrap()[2] = good;
    assert_eq!(p.pair(Duration::from_secs(10)).unwrap(), Pairing::Paired);
    assert_eq!(m.askers().len(), 0);
}

#[test]
fn a_refused_record_goes_only_when_another_one_works() {
    let _t = turn();
    let m = fresh();
    let (old, new) = (mock::record("OLD"), mock::record("APPLE"));
    *m.records.0.lock().unwrap() = vec![old.clone()];
    assert!(!m.mux().phone(UDID).trusted().unwrap());
    assert!(m.records.1.lock().unwrap().is_empty());
    m.trusts.lock().unwrap().insert("APPLE".into());
    m.records.0.lock().unwrap().push(new);
    assert!(m.mux().phone(UDID).trusted().unwrap());
    assert_eq!(*m.records.1.lock().unwrap(), [old]);
}

#[test]
fn a_no_is_not_asked_about_again() {
    let _t = turn();
    let m = fresh();
    let p = m.mux().phone(UDID);
    until("a question", || {
        p.pair(Duration::from_millis(50)).unwrap();
        m.shown() == 1
    });
    m.tap(false);
    assert_eq!(p.pair(Duration::from_secs(10)).unwrap(), Pairing::Denied);
    for _ in 0..3 {
        assert_eq!(p.pair(Duration::from_secs(1)).unwrap(), Pairing::Denied);
    }
    // not after a reconnect either
    m.drop_all();
    assert_eq!(p.pair(Duration::from_secs(1)).unwrap(), Pairing::Denied);
    assert_eq!(m.shown(), 1);
    // only when the user wants it
    p.ask_again();
    until("a new question", || {
        p.pair(Duration::from_millis(50)).unwrap();
        m.shown() == 2
    });
    m.tap(true);
    assert_eq!(p.pair(Duration::from_secs(10)).unwrap(), Pairing::Paired);
}

#[test]
fn a_locked_phone_gets_its_one_question_later() {
    let _t = turn();
    let m = fresh();
    m.screen.lock().unwrap().locked = true;
    // while it is locked nobody can answer Apple's question, so the time doesn't count
    let p = m.mux().apple(Duration::from_secs(1)).phone(UDID);
    becomes(&p, Pairing::Locked);
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!((p.pair(Duration::from_millis(50)).unwrap(), m.askers().len()), (Pairing::Locked, 0));
    drop(p);

    let p = m.mux().phone(UDID);
    becomes(&p, Pairing::Locked);
    std::thread::sleep(Duration::from_secs(3));
    m.screen.lock().unwrap().locked = false;
    until("a question", || m.shown() == 1);
    m.tap(true);
    assert_eq!(p.pair(Duration::from_secs(10)).unwrap(), Pairing::Paired);
    assert_eq!((m.shown(), m.askers().len()), (1, 1));
}

#[test]
fn a_phone_that_reconnects_keeps_its_question() {
    let _t = turn();
    let m = fresh();
    let p = m.mux().phone(UDID);
    until("a question", || {
        p.pair(Duration::from_millis(50)).unwrap();
        m.shown() == 1
    });
    m.drop_all();
    until("asking on", || log().contains(OPEN));
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(m.shown(), 1);
    // answered while nobody was connected, and gone again at once
    m.tap(true);
    m.unplug();
    std::thread::sleep(Duration::from_secs(1));
    m.attached.store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(p.pair(Duration::from_secs(20)).unwrap(), Pairing::Paired);
    assert_eq!((m.shown(), m.askers().len()), (1, 1));
    assert!(p.trusted().unwrap());
}

#[test]
fn an_unplugged_phone_is_asked_as_the_same_host() {
    let _t = turn();
    let m = fresh();
    let p = m.mux().phone(UDID);
    until("a question", || {
        p.pair(Duration::from_millis(50)).unwrap();
        m.shown() == 1
    });
    // the question went with the cable, unanswered
    unplug(&m);
    std::thread::sleep(Duration::from_secs(1));
    m.attached.store(true, std::sync::atomic::Ordering::SeqCst);
    until("the question again", || m.screen.lock().unwrap().open.is_some());
    m.tap(true);
    assert_eq!(p.pair(Duration::from_secs(20)).unwrap(), Pairing::Paired);
    assert_eq!(m.askers().len(), 1);
}

#[test]
fn a_loose_cable_does_not_ask_forever() {
    let _t = turn();
    let m = fresh();
    let p = m.mux().phone(UDID);
    let end = Instant::now() + Duration::from_secs(90);
    let mut n = 0;
    loop {
        assert!(Instant::now() < end);
        if p.pair(Duration::from_millis(50)).is_err_and(|e| e.detail.contains("keeps disconnecting")) {
            break;
        }
        if m.shown() > n {
            n = m.shown();
            m.screen.lock().unwrap().open = None;
            m.drop_all();
        }
    }
    assert!(n <= 4, "{n}");
    // nor does calling again start over
    assert!(p.pair(Duration::from_secs(3)).is_err());
    assert_eq!(m.shown(), n);
}

#[test]
fn both_ways_to_the_phone_ask_the_same_question() {
    let _t = turn();
    let m = fresh();
    let asked = Asked::default();
    let p = m.mux().asked(asked.clone()).phone(UDID);
    until("a question", || {
        p.pair(Duration::from_millis(50)).unwrap();
        m.shown() == 1
    });
    drop(p);
    let q = m.mux().asked(asked).apple(Duration::from_secs(60)).phone(UDID);
    until("the second way", || {
        q.pair(Duration::from_millis(50)).unwrap();
        log().contains(OPEN)
    });
    m.tap(true);
    assert_eq!(q.pair(Duration::from_secs(20)).unwrap(), Pairing::Paired);
    assert_eq!((m.shown(), m.askers().len()), (1, 1));
}
