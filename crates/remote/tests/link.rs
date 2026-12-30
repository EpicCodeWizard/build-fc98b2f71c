//! The link against a stand-in for the relay, an honest one and one that was taken over.

mod relay;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use relay::*;
use remote::keys;
use remote::link::{Answering, Link, Reply, Report, Request};
use remote::store::{Settings, Store};
use tokio::task::JoinHandle;

struct Pc {
    store: Store,
    dir: std::path::PathBuf,
    key: String,
    pc_key: String,
    allowed: Arc<AtomicBool>,
    seen: Arc<Mutex<Vec<Request>>>,
    /// Answers that were dropped before they were done.
    dropped: Arc<AtomicUsize>,
    runs: JoinHandle<()>,
}

impl Drop for Pc {
    fn drop(&mut self) {
        self.runs.abort();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct Dropped(Arc<AtomicUsize>, bool);

impl Dropped {
    fn done(mut self) {
        self.1 = true;
    }
}

impl Drop for Dropped {
    fn drop(&mut self) {
        if !self.1 {
            self.0.fetch_add(1, SeqCst);
        }
    }
}

/// Answers with the body it got; `big`, `wait`, `panic`, `redirect` in it do what they say.
fn pc(r: &Relay) -> Pc {
    let (key, pc_key) = (keys::fresh(keys::CLIENT).unwrap(), keys::fresh(keys::PC).unwrap());
    let dir = std::env::temp_dir().join(format!("iphone-mcp-link-{}", &key[4..20]));
    let store = Store::new(&dir, None);
    let client = keys::hash(&key);
    store.keep(&Settings { relay: r.address.clone(), name: "sam".into(), pc_key: pc_key.clone(), client, registered: Some(client), waiting: None }).unwrap();
    store.turn_on().unwrap();
    let (seen, dropped, allowed) = (Arc::new(Mutex::new(Vec::new())), Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(true)));
    let (s, d, a) = (seen.clone(), dropped.clone(), allowed.clone());
    let answer = Arc::new(move |r: Request| -> Answering {
        let text = String::from_utf8_lossy(&r.body).into_owned();
        s.lock().unwrap().push(r);
        let guard = Dropped(d.clone(), false);
        Box::pin(async move {
            // all of it, or it would be dropped before the work begins
            let guard = guard;
            if text.contains("wait") {
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
            assert!(!text.contains("panic"), "as asked");
            guard.done();
            match &*text {
                "big" => Reply { status: 200, json: Some(vec![b'x'; 1 << 20]) },
                "too big" => Reply { status: 200, json: Some(vec![b'x'; 5 << 20]) },
                "redirect" => Reply { status: 302, json: None },
                "nothing" => Reply { status: 202, json: None },
                t => Reply { status: 200, json: Some(t.into()) },
            }
        })
    });
    let link = Link { store: store.clone(), report: Report::new(store.clone()), answer, allowed: Box::new(move || a.load(SeqCst)), pace: 0.001 };
    let runs = tokio::spawn(async move { link.run().await });
    Pc { store, dir, key, pc_key, allowed, seen, dropped, runs }
}

impl Pc {
    async fn ends(&mut self) {
        tokio::time::timeout(Duration::from_secs(5), &mut self.runs).await.expect("it still runs").unwrap();
        assert!(!self.store.state().connected && self.store.on().is_none());
    }
}

async fn until(mut f: impl FnMut() -> bool) {
    for _ in 0..500 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("it never came");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn calls_go_in_and_answers_come_out() {
    let mut r = Relay::start().await;
    let p = pc(&r);
    let mut c = r.link().await;
    assert_eq!((c.header("authorization"), c.header("x-relay-protocol"), c.header("x-relay-name")), (&*format!("Bearer {}", p.pc_key), "1", "sam"));
    assert_eq!(c.call(1, &p.key, b"{}").await, (200, b"{}".to_vec()));
    assert_eq!(c.call(2, &p.key, b"nothing").await, (202, vec![]));
    assert_eq!(c.call(3, &p.key, b"redirect").await, (500, vec![]), "only what the relay takes");
    // four times the window, so it only comes with credit
    assert_eq!(c.call(4, &p.key, b"big").await.1.len(), 1 << 20);
    let (s, b) = c.call(5, &p.key, b"too big").await;
    assert!(s == 500 && String::from_utf8(b).unwrap().contains("too big for remote access"));
    assert!(p.store.state().connected);
    // the key stays here
    assert!(p.seen.lock().unwrap().iter().all(|r| r.headers.iter().all(|h| h.0 != "authorization") && r.headers.iter().any(|h| h.0 == "content-type")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mixed_calls_keep_their_own_answers() {
    let mut r = Relay::start().await;
    let p = pc(&r);
    let mut c = r.link().await;
    let auth = format!("authorization: Bearer {}\n", p.key);
    for id in 10..18u64 {
        c.send(OPEN, id, auth.as_bytes()).await;
    }
    for part in ["a", "b"] {
        for id in (10..18u64).rev() {
            c.send(BODY, id, format!("{part}{id}").as_bytes()).await;
        }
    }
    assert!(p.seen.lock().unwrap().is_empty(), "nothing before END");
    for id in 10..18u64 {
        c.send(END, id, b"").await;
    }
    let mut ends = 0;
    while ends < 8 {
        let (k, id, b) = c.recv().await;
        match k {
            HEAD => assert_eq!(b[..2], [0, 200]),
            FROM_BODY => assert_eq!(b, format!("a{id}b{id}").as_bytes()),
            FROM_END => ends += 1,
            k => panic!("{k}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wrong_key_gets_nothing_even_if_the_relay_let_it_through() {
    let mut r = Relay::start().await;
    let p = pc(&r);
    let mut c = r.link().await;
    let other = keys::fresh(keys::CLIENT).unwrap();
    assert_eq!(c.call(1, &other, b"{}").await, (401, vec![]));
    c.send(OPEN, 2, b"accept: x\n").await;
    assert_eq!(c.answer(2).await.0, 401);
    c.send(OPEN, 3, format!("authorization: Bearer {}\nauthorization: Bearer {other}\n", p.key).as_bytes()).await;
    assert_eq!(c.answer(3).await.0, 401, "two keys");
    assert!(p.seen.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_key_holds_at_once_and_the_relay_is_told() {
    let mut r = Relay::start().await;
    let p = pc(&r);
    let mut c = r.link().await;
    c.open(1, &p.key, b"wait").await;
    until(|| p.seen.lock().unwrap().len() == 1).await;
    assert_eq!(p.dropped.load(SeqCst), 0);
    let new = keys::fresh(keys::CLIENT).unwrap();
    let mut s = p.store.settings().unwrap().unwrap();
    s.client = keys::hash(&new);
    p.store.keep(&s).unwrap();
    c.send(OPEN, 2, format!("authorization: Bearer {}\n", p.key).as_bytes()).await;
    let (mut refused, mut told) = (false, None);
    while !(refused && told.is_some()) {
        match c.recv().await {
            (HEAD, 2, b) => refused = b[..2] == [1, 145],
            (FROM_END, 2, _) => {}
            (CLIENT_KEY, id, h) => told = Some((id, h)),
            m => panic!("{m:?}"),
        }
    }
    let (id, h) = told.unwrap();
    assert_eq!(h, keys::hash(&new));
    until(|| p.dropped.load(SeqCst) == 1).await;
    assert!(p.store.state().confirmed.is_none());
    c.send(DONE, id, &[0]).await;
    until(|| p.store.state().confirmed == Some(keys::hash(&new))).await;
    assert_eq!(c.call(4, &new, b"{}").await.0, 200);
    // not told again, on this link or the next
    c.close(1001).await;
    let mut c = r.link().await;
    assert!(c.try_recv(Duration::from_millis(1500)).await.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_the_relay_could_not_save_is_said() {
    let mut r = Relay::start().await;
    let p = pc(&r);
    let mut c = r.link().await;
    let mut s = p.store.settings().unwrap().unwrap();
    s.client = [7; 32];
    p.store.keep(&s).unwrap();
    let (k, id, _) = c.recv().await;
    assert_eq!(k, CLIENT_KEY);
    c.send(DONE, id, &[1]).await;
    until(|| p.store.state().trouble.is_some_and(|t| t.contains("from tomorrow"))).await;
    assert!(p.store.state().confirmed.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_more_than_the_credit_is_sent_and_others_go_on() {
    let mut r = Relay::start().await;
    let p = pc(&r);
    let mut c = r.raw().await;
    c.hello("window: 65536\n").await;
    c.open(1, &p.key, b"big").await;
    assert_eq!(c.recv().await.0, HEAD);
    assert_eq!(c.recv().await.2.len(), 65536);
    assert!(c.try_recv(Duration::from_millis(400)).await.is_none(), "more than the credit");
    assert_eq!(c.call(2, &p.key, b"{}").await.0, 200);
    c.send(CREDIT, 1, &65536u32.to_be_bytes()).await;
    assert_eq!(c.recv().await, (FROM_BODY, 1, vec![b'x'; 65536]));
    c.send(CANCEL, 1, b"").await;
    c.send(CREDIT, 1, &u32::MAX.to_be_bytes()).await;
    assert!(c.try_recv(Duration::from_millis(400)).await.is_none(), "after a cancel");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_ends_the_work() {
    let mut r = Relay::start().await;
    let p = pc(&r);
    let mut c = r.link().await;
    c.open(1, &p.key, b"wait").await;
    until(|| p.seen.lock().unwrap().len() == 1).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(p.dropped.load(SeqCst), 0, "it is still at work");
    c.send(CANCEL, 1, b"").await;
    until(|| p.dropped.load(SeqCst) == 1).await;
    // cut off before its end: it never began
    c.send(OPEN, 2, format!("authorization: Bearer {}\n", p.key).as_bytes()).await;
    c.send(BODY, 2, b"{}").await;
    c.send(CANCEL, 2, b"").await;
    c.send(END, 2, b"").await;
    assert_eq!(c.call(3, &p.key, b"{}").await.0, 200);
    assert_eq!((p.seen.lock().unwrap().len(), p.dropped.load(SeqCst)), (2, 1), "what was answered is not cut off");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn off_ends_everything() {
    let mut r = Relay::start().await;
    let mut p = pc(&r);
    let mut c = r.link().await;
    c.open(1, &p.key, b"wait").await;
    until(|| p.seen.lock().unwrap().len() == 1).await;
    assert_eq!(p.dropped.load(SeqCst), 0);
    p.store.turn_off().unwrap();
    // the very next call already
    c.send(OPEN, 2, format!("authorization: Bearer {}\n", p.key).as_bytes()).await;
    if let Some(m) = c.try_recv(Duration::from_secs(5)).await {
        assert_eq!((m.0, &m.2[..2]), (HEAD, &[1u8, 247][..]));
    }
    p.ends().await;
    assert_eq!((p.dropped.load(SeqCst), p.seen.lock().unwrap().len()), (1, 1));
    r.nobody(Duration::from_millis(500)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_ends_it_too() {
    let mut r = Relay::start().await;
    let mut p = pc(&r);
    let _c = r.link().await;
    p.allowed.store(false, SeqCst);
    p.ends().await;
    // `start` alone doesn't bring it back
    p.allowed.store(true, SeqCst);
    assert!(p.store.on().is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replaced_pc_does_not_fight_back() {
    let mut r = Relay::start().await;
    for (code, says) in [(4000, "Another PC"), (4001, "blocked"), (4002, "given up"), (4003, "update")] {
        let mut p = pc(&r);
        r.link().await.close(code).await;
        p.ends().await;
        assert!(p.store.state().trouble.unwrap().contains(says), "{code}");
        r.nobody(Duration::from_millis(300)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_comes_back_after_a_restart_of_the_relay() {
    let mut r = Relay::start().await;
    let p = pc(&r);
    for code in [1001, 4004, 4005] {
        r.link().await.close(code).await;
    }
    drop(r.link().await);
    r.refuse.lock().unwrap().extend([(503, None), (502, None), (429, Some(1)), (500, None)]);
    drop(r.link().await);
    let mut c = r.link().await;
    assert!(r.refuse.lock().unwrap().is_empty());
    assert_eq!(c.call(1, &p.key, b"{}").await.0, 200);
    assert_eq!(p.store.state().trouble, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_that_waiting_does_not_cure_ends_it() {
    let mut r = Relay::start().await;
    for (status, says) in [(401, "doesn't know this name"), (403, "blocked"), (426, "update")] {
        r.refuse.lock().unwrap().push_back((status, None));
        let mut p = pc(&r);
        p.ends().await;
        assert!(p.store.state().trouble.unwrap().contains(says), "{status}");
    }
    let mut p = pc(&r);
    let mut c = r.raw().await;
    c.send(HELLO, 0, b"protocol: 2\n").await;
    p.ends().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_name_is_given_up_only_when_the_relay_says_so() {
    let mut r = Relay::start().await;
    let pc_key = keys::fresh(keys::PC).unwrap();
    let s = Settings { relay: r.address.clone(), name: "sam".into(), pc_key: pc_key.clone(), client: [1; 32], registered: Some([1; 32]), waiting: None };
    // the link before it ended just now
    r.refuse.lock().unwrap().push_back((429, Some(1)));
    for (answer, ok) in [(Some(0), true), (Some(2), false), (None, true)] {
        let s = s.clone();
        let t = tokio::spawn(async move { remote::link::give_up(&s).await });
        let mut c = r.link().await;
        assert_eq!(c.header("authorization"), format!("Bearer {pc_key}"));
        let (k, id, b) = c.recv().await;
        assert_eq!((k, b.len()), (GIVE_UP, 0));
        match answer {
            Some(a) => c.send(DONE, id, &[a]).await,
            // its answer got lost, but not what became of the name
            None => c.close(4002).await,
        }
        assert_eq!(t.await.unwrap().is_ok(), ok, "{answer:?}");
    }
    // it knew the name no more
    r.refuse.lock().unwrap().push_back((401, None));
    assert!(remote::link::give_up(&s).await.is_ok());
    r.refuse.lock().unwrap().push_back((403, None));
    assert!(remote::link::give_up(&s).await.unwrap_err().contains("blocked"));
}

/// The relay was taken over: it knows the key, and sends what an honest one never would.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relay_that_was_taken_over_gets_no_further_than_the_limits() {
    let mut r = Relay::start().await;
    let p = pc(&r);
    let mut c = r.raw().await;
    c.hello("calls: 1000\nrequest-max: 1000000000\n").await;
    let auth = format!("authorization: Bearer {}\n", p.key);
    // too big a request
    c.send(OPEN, 1, auth.as_bytes()).await;
    for _ in 0..17 {
        c.send(BODY, 1, &[b'x'; 65536]).await;
    }
    assert_eq!(c.answer(1).await, (400, vec![]));
    assert!(p.seen.lock().unwrap().is_empty());
    // a panic ends one call
    c.open(2, &p.key, b"panic").await;
    assert_eq!(c.recv().await, (FAIL, 2, vec![]));
    // too many at once
    for id in 10..18 {
        c.open(id, &p.key, b"wait").await;
    }
    c.send(OPEN, 18, auth.as_bytes()).await;
    assert_eq!(c.answer(18).await.0, 429);
    for id in 10..18 {
        c.send(CANCEL, id, b"").await;
    }
    // too many in a row
    let mut busy = 0;
    for id in 100..160 {
        busy += (c.call(id, &p.key, b"{}").await.0 == 429) as u32;
    }
    assert!(busy >= 20, "{busy}");
    // nonsense ends the link, and it comes back
    for bad in [vec![], vec![1; 5], [&[OPEN][..], &[0; 8], b"\xff\xff\n"].concat(), vec![2; 73 << 10]] {
        use futures_util::SinkExt;
        c.ws.send(tokio_tungstenite::tungstenite::Message::Binary(bad.into())).await.unwrap();
        c = r.link().await;
    }
    // a call before HELLO
    drop(c);
    let mut c = r.raw().await;
    c.open(1, &p.key, b"{}").await;
    assert!(c.try_recv(Duration::from_secs(2)).await.is_none());
}
