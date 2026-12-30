//! A simulated phone with both services, behind the same driver as a real one.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tokio::sync::mpsc;

use super::radio::{Ev, Events, Link, Radio, Service, Write};
use super::*;
use crate::ancs::error::{AppError, AppResult};
use crate::ancs::wire;

/// What the phone does when a button is pressed.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Reacts {
    Goes,
    /// Takes it, and nothing happens.
    Not,
    Refuses,
    /// Its answer gets lost.
    Silent,
    /// The link drops with it.
    Drops,
    /// A call comes in.
    Rings,
}

#[derive(Clone, Debug)]
struct Note {
    uid: u32,
    app: &'static str,
    title: String,
    message: String,
    category: u8,
    positive: &'static str,
    negative: &'static str,
    reacts: Reacts,
}

fn note(app: &'static str, title: &str, message: &str) -> Note {
    Note { uid: 0, app, title: title.into(), message: message.into(), category: 4, positive: "", negative: "Löschen", reacts: Reacts::Goes }
}

struct State {
    sharing: bool,
    notes: Vec<Note>,
    last_uid: u32,
    apps: HashMap<u32, &'static str>,
    /// Bytes per answer packet.
    mtu: usize,
    link: Option<mpsc::UnboundedSender<Ev>>,
    subscribed: HashSet<&'static str>,
    opened: u32,
    tries: u32,
    /// Everything the PC wrote.
    asked: Vec<Vec<u8>>,
    pressed: Vec<(u32, bool)>,
    /// Text requests get no answer.
    mute: bool,
    /// Nor do others.
    hush: bool,
    /// How long the answer to a question's write takes.
    slow_answers: Duration,

    media: bool,
    same: bool,
    player: &'static str,
    playing: Option<bool>,
    volume: f32,
    title: &'static str,
    index: u32,
    /// The player takes commands and does nothing.
    deaf: bool,
    drop_on_command: bool,
    /// How long the answer to a command takes.
    slow: Duration,
    commands: Vec<u8>,
    watches: Vec<u8>,
}

#[derive(Clone)]
struct Phone(Arc<Mutex<State>>);

fn name(app: &str) -> &'static str {
    match app {
        "com.chat" => "Chat",
        "com.bank" => "Bank",
        "com.phone" => "Telefon",
        "com.two.a" | "com.two.b" => "Two",
        _ => "",
    }
}

impl Phone {
    fn new() -> Phone {
        Phone(Arc::new(Mutex::new(State {
            sharing: true,
            notes: Vec::new(),
            last_uid: 0,
            apps: HashMap::new(),
            mtu: 20,
            link: None,
            subscribed: HashSet::new(),
            opened: 0,
            tries: 0,
            asked: Vec::new(),
            pressed: Vec::new(),
            mute: false,
            hush: false,
            slow_answers: Duration::ZERO,
            media: false,
            same: true,
            player: "Tunes",
            playing: Some(false),
            volume: 0.5,
            title: "Song",
            index: 0,
            deaf: false,
            drop_on_command: false,
            slow: Duration::ZERO,
            commands: Vec::new(),
            watches: Vec::new(),
        })))
    }

    fn get(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }

    fn notify(&self, n: Note) -> u32 {
        self.get().add(n)
    }

    fn start(&self, options: Options) -> AncsInbox {
        self.start_for(options, Duration::from_secs(60))
    }

    fn start_for(&self, options: Options, grant: Duration) -> AncsInbox {
        let me = self.clone();
        let ms = Duration::from_millis;
        let times = Times { answer: ms(150), read: ms(1500), act: ms(1000), gone: ms(200), grant, code: ms(1200), rings: ms(1000), quiet: ms(30), sweep: ms(20) };
        let b = AncsInbox::over(move || me, options, times, |_| {});
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end && self.get().tries == 0 || b.state() == Tri::Unknown {
            std::thread::sleep(ms(2));
        }
        b
    }

    fn inbox(&self) -> AncsInbox {
        self.start(Options::default())
    }

    /// Requests for more than the app, by the app they were for.
    fn read_out(&self) -> Vec<&'static str> {
        let s = self.get();
        let more = s.asked.iter().filter(|a| a[0] == 0 && a.len() > 6);
        more.map(|a| s.apps[&u32::from_le_bytes(a[1..5].try_into().unwrap())]).collect()
    }
}

impl AncsInbox {
    /// What is kept, whoever may read it.
    fn list(&self) -> Vec<Notification> {
        self.shared.kept().live().map(|e| e.n.clone()).collect()
    }
}

impl State {
    fn send(&self, e: Ev) {
        if let Some(l) = &self.link {
            let _ = l.send(e);
        }
    }

    fn source(&self, kind: u8, flags: u8, n: &Note) {
        if self.subscribed.contains("ancs") {
            let flags = flags | (!n.positive.is_empty() as u8) << 3 | (!n.negative.is_empty() as u8) << 4;
            self.send(Ev::Source([&[kind, flags, n.category, 1][..], &n.uid.to_le_bytes()].concat()));
        }
    }

    fn add(&mut self, mut n: Note) -> u32 {
        self.last_uid += 1;
        n.uid = self.last_uid;
        self.apps.insert(n.uid, n.app);
        self.source(0, 0, &n);
        self.notes.push(n);
        self.last_uid
    }

    fn change(&mut self, title: &str, message: &str) {
        let i = self.notes.iter().position(|n| n.title == title).unwrap();
        self.notes[i].message = message.into();
        let n = self.notes[i].clone();
        self.source(1, 0, &n);
    }

    fn take(&mut self, uid: u32) {
        if let Some(i) = self.notes.iter().position(|n| n.uid == uid) {
            let n = self.notes.remove(i);
            self.source(2, 0, &n);
        }
    }

    fn cut(&mut self) {
        self.send(Ev::Down);
        self.link = None;
        self.subscribed.clear();
    }

    fn control(&mut self, b: &[u8]) -> std::result::Result<(), u8> {
        self.asked.push(b.to_vec());
        let mut answer = b[..5.min(b.len())].to_vec();
        match b[0] {
            0 => {
                let uid = u32::from_le_bytes(b[1..5].try_into().unwrap());
                let n = self.notes.iter().find(|n| n.uid == uid).ok_or(0xA2)?.clone();
                let mut i = 5;
                while i < b.len() {
                    let id = b[i];
                    i += if matches!(id, 1..=3) { 3 } else { 1 };
                    let v = match id {
                        wire::APP_ID => n.app,
                        wire::TITLE => &n.title,
                        wire::MESSAGE => &n.message,
                        wire::DATE => "20261227T140501",
                        wire::POSITIVE_LABEL => n.positive,
                        wire::NEGATIVE_LABEL => n.negative,
                        _ => "",
                    };
                    answer.push(id);
                    answer.extend((v.len() as u16).to_le_bytes());
                    answer.extend(v.bytes());
                }
                if self.hush || self.mute && b.len() > 6 {
                    return Ok(());
                }
            }
            1 => {
                let id = String::from_utf8_lossy(&b[1..b.len() - 2]).into_owned();
                answer = [b"\x01", id.as_bytes(), &[0, 0]].concat();
                answer.extend((name(&id).len() as u16).to_le_bytes());
                answer.extend(name(&id).bytes());
            }
            _ => {
                let uid = u32::from_le_bytes(b[1..5].try_into().unwrap());
                let n = self.notes.iter().find(|n| n.uid == uid).ok_or(0xA2)?.clone();
                self.pressed.push((uid, b[5] == 0));
                match n.reacts {
                    Reacts::Goes => self.take(uid),
                    Reacts::Not | Reacts::Silent => {}
                    Reacts::Refuses => return Err(0xA3),
                    Reacts::Drops => self.cut(),
                    Reacts::Rings => {
                        self.take(uid);
                        self.add(Note { category: 1, positive: "Annehmen", negative: "Ablehnen", ..note("com.phone", "Somebody", "") });
                    }
                }
                return Ok(());
            }
        }
        for part in answer.chunks(self.mtu) {
            self.send(Ev::Data(part.to_vec()));
        }
        Ok(())
    }

    fn tell(&self, entity: u8, attribute: u8, v: &str) {
        if self.watches.contains(&entity) {
            self.send(Ev::Media([&[entity, attribute, 0], v.as_bytes()].concat()));
        }
    }

    fn tell_all(&self) {
        self.tell(0, 0, self.player);
        self.tell(0, 1, &self.playing.map(|p| format!("{0},{0}.0,10.0", p as u8)).unwrap_or_default());
        self.tell(0, 2, &self.volume.to_string());
        self.tell(1, 0, &self.index.to_string());
        for (a, v) in [(0, "Band"), (1, "Record"), (2, self.title), (3, "200")] {
            self.tell(2, a, v);
        }
    }

    fn command(&mut self, c: u8) {
        self.commands.push(c);
        if self.drop_on_command {
            return self.cut();
        }
        if self.deaf {
            return;
        }
        match c {
            0 => self.playing = Some(true),
            1 => self.playing = Some(false),
            2 => self.playing = self.playing.map(|p| !p),
            // like some players, this one starts with it
            3 | 4 => (self.index, self.playing) = (self.index + 1, Some(true)),
            5 => self.volume = (self.volume + 0.0625).min(1.0),
            6 => self.volume = (self.volume - 0.0625).max(0.0),
            _ => {}
        }
        self.tell_all();
    }
}

struct SimEvents(mpsc::UnboundedReceiver<Ev>);

impl Events for SimEvents {
    async fn next(&mut self) -> Ev {
        self.0.recv().await.unwrap_or(Ev::Down)
    }
}

impl Radio for Phone {
    type Link = Phone;

    async fn open(&mut self) -> AppResult<(Phone, SimEvents)> {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut s = self.get();
        (s.link, s.opened) = (Some(tx), s.opened + 1);
        s.watches.clear();
        drop(s);
        Ok((self.clone(), SimEvents(rx)))
    }
}

impl Link for Phone {
    type Events = SimEvents;

    async fn subscribe(&self, what: Service) -> AppResult<()> {
        tokio::time::sleep(Duration::from_millis(1)).await;
        let mut s = self.get();
        match what {
            Service::Notifications => {
                s.tries += 1;
                if !s.sharing {
                    return Err(AppError::Bluetooth("ATT access denied enabling notifications (security error)".into()));
                }
                s.subscribed.insert("ancs");
                for n in &s.notes {
                    s.source(0, 4, n);
                }
            }
            Service::Media if s.media => drop(s.subscribed.insert("ams")),
            Service::Media => return Err(AppError::Bluetooth("the phone has no media service".into())),
        }
        Ok(())
    }

    async fn same(&self, what: Service) -> bool {
        let s = self.get();
        what == Service::Notifications || s.media && s.same
    }

    fn write(&self, w: Write) -> impl std::future::Future<Output = AppResult<()>> {
        let mut s = self.get();
        let command = matches!(w, Write::Command(_));
        let act = if let Write::ControlPoint(b) = &w { (b[0] == 2).then(|| u32::from_le_bytes(b[1..5].try_into().unwrap())) } else { None };
        let silent = act.is_some_and(|uid| s.notes.iter().any(|n| n.uid == uid && n.reacts == Reacts::Silent));
        let r = match w {
            Write::ControlPoint(b) => s.control(&b),
            Write::Command(c) => {
                s.command(c);
                Ok(())
            }
            Write::Watch(b) => {
                s.watches.push(b[0]);
                s.tell_all();
                Ok(())
            }
        };
        let r = r.map_err(|c| AppError::Bluetooth(format!("Control Point write protocol error 0x{c:02X}")));
        let r = if silent { Err(AppError::Bluetooth("Control Point write timed out after 8 s: the phone did not answer".into())) } else { r };
        let slow = if command { s.slow } else { s.slow_answers };
        async move {
            if !slow.is_zero() {
                tokio::time::sleep(slow).await;
            }
            r
        }
    }

    async fn whole(&self, _: u8, _: u8) -> AppResult<Vec<u8>> {
        Err(AppError::Bluetooth("none".into()))
    }
}

const NEVER: &dyn Fn() -> bool = &|| false;
const MS: Duration = Duration::from_millis(1);

fn wait_for(what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !f() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(2 * MS);
    }
}

mod notifications {
    use super::*;

    #[test]
    fn nothing_of_an_app_that_nobody_named_is_asked_for() {
        let p = Phone::new();
        for t in ["one", "two"] {
            p.notify(note("com.bank", t, "secret"));
        }
        p.notify(note("com.chat", "Ann", "hi"));
        let b = p.inbox();
        let o = b.overview().unwrap();
        assert!(o.complete);
        let mut counts: Vec<_> = o.apps.iter().map(|a| (a.app.as_str(), a.count)).collect();
        counts.sort();
        assert_eq!(counts, [("Bank", 2), ("Chat", 1)]);
        assert!(b.list().iter().all(|n| n.title.is_empty() && n.message.is_empty()));
        assert!(p.read_out().is_empty());
        let r = b.read("chat", NEVER).unwrap();
        assert_eq!((r.unread, r.notifications.len(), r.notifications[0].message.as_str()), (0, 1, "hi"));
        p.notify(note("com.bank", "three", "secret"));
        p.notify(note("com.chat", "Bob", "yo"));
        wait_for("both came", || b.list().len() == 5);
        assert!(p.read_out().iter().all(|a| *a == "com.chat"));
        assert!(b.list().iter().filter(|n| n.app == "Bank").all(|n| n.title.is_empty()));
    }

    #[test]
    fn gone_ones_are_left_out() {
        let p = Phone::new();
        let id = p.notify(note("com.chat", "Ann", "hi"));
        p.notify(note("com.chat", "Bob", "yo"));
        let b = p.inbox();
        assert_eq!(b.read("Chat", NEVER).unwrap().notifications.len(), 2);
        p.get().take(id);
        wait_for("it goes", || b.list().len() == 1);
        assert_eq!(b.read("Chat", NEVER).unwrap().notifications[0].title, "Bob");
    }

    #[test]
    fn a_forgotten_app_is_read_no_more() {
        let p = Phone::new();
        p.notify(note("com.chat", "Ann", "hi"));
        let b = p.inbox();
        b.read("com.chat", NEVER).unwrap();
        b.forget("Chat").unwrap();
        assert!(b.list()[0].title.is_empty());
        std::thread::sleep(20 * MS);
        let n = p.read_out().len();
        p.notify(note("com.chat", "Bob", "yo"));
        wait_for("it came", || b.list().len() == 2);
        assert_eq!(p.read_out().len(), n);
        b.allow("Chat").unwrap();
        wait_for("both are read", || b.list().iter().all(|n| !n.title.is_empty()));
    }

    #[test]
    fn next_gives_one_that_comes_not_one_that_is_there() {
        let p = Phone::new();
        p.notify(note("com.chat", "old", ""));
        let b = p.inbox();
        let q = p.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(50 * MS);
            q.notify(note("com.bank", "new", ""));
            q.notify(note("com.chat", "other", ""));
            q.notify(note("com.chat", "new", ""));
        });
        let n = b.next("Chat", &|n| n.title == "new", 3000 * MS, NEVER).unwrap();
        assert_eq!(n.app, "Chat");
        t.join().unwrap();
        assert_eq!(b.next("Chat", &|_| true, 60 * MS, NEVER).unwrap_err().code, Code::WaitTimeout);
        assert_eq!(b.next("Chat", &|_| true, 60_000 * MS, &|| true).unwrap_err().code, Code::Cancelled);
        assert_eq!(b.arrives("Bank", None, 60 * MS, NEVER).unwrap_err().code, Code::WaitTimeout);
        let q = p.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(50 * MS);
            q.notify(note("com.bank", "x", "y"));
        });
        b.arrives("Bank", None, 3000 * MS, NEVER).unwrap();
        t.join().unwrap();
        assert!(!p.read_out().contains(&"com.bank"), "that one came is all it takes");
    }

    #[test]
    fn a_phone_that_shows_nothing_is_no_wait() {
        let p = Phone::new();
        let b = p.inbox();
        let t = Instant::now();
        assert_eq!(b.overview().unwrap(), NotificationOverview { apps: Vec::new(), complete: true });
        assert!(b.read("Chat", NEVER).unwrap().notifications.is_empty());
        assert!(t.elapsed() < Duration::from_secs(1));
        // named before it was heard of, forgotten by its id
        p.notify(note("com.chat", "Ann", "hi"));
        wait_for("read", || b.list().iter().any(|n| n.title == "Ann"));
        b.forget("com.chat").unwrap();
        p.notify(note("com.chat", "Bob", "yo"));
        wait_for("it came", || b.list().len() == 2);
        assert!(b.list().iter().all(|n| n.title.is_empty()));
    }

    #[test]
    fn an_app_is_forgotten_by_itself() {
        let p = Phone::new();
        p.notify(note("com.chat", "Ann", "hi"));
        let b = p.start_for(Options::default(), 150 * MS);
        assert_eq!(b.read("Chat", NEVER).unwrap().notifications.len(), 1);
        wait_for("dropped here", || b.list()[0].title.is_empty());
        let n = p.read_out().len();
        std::thread::sleep(50 * MS);
        p.notify(note("com.chat", "Bob", "yo"));
        wait_for("it came", || b.list().len() == 2);
        assert_eq!(p.read_out().len(), n, "and not asked for");
    }

    fn number(b: &AncsInbox) -> u64 {
        wait_for("it can be told", || b.arrived().is_some());
        b.arrived().unwrap().number
    }

    #[test]
    fn one_that_came_after_a_number_counts_though_it_is_gone() {
        let p = Phone::new();
        p.notify(note("com.chat", "old", ""));
        let b = p.inbox();
        assert_eq!(number(&b), 0, "it was there before");
        assert_eq!(b.arrived().unwrap().ago, None);
        assert_eq!(b.arrives("Chat", Some(0), 60 * MS, NEVER).unwrap_err().code, Code::WaitTimeout);
        let first = p.notify(note("com.chat", "a", ""));
        wait_for("it came", || number(&b) == 1);
        assert!(b.arrived().unwrap().ago.unwrap() < Duration::from_secs(5));
        // it counts before its app is known, and one that goes before that never counts for its app
        b.arrives("com.chat", Some(0), 5000 * MS, NEVER).unwrap();
        // one goes while another comes: the list is as long as before
        p.get().take(first);
        let other = p.notify(note("com.bank", "b", ""));
        wait_for("the other came", || number(&b) == 2);
        b.arrives("Bank", Some(1), 5000 * MS, NEVER).unwrap();
        assert_eq!(b.list().len(), 2);
        assert!(b.arrives("Chat", Some(1), 60 * MS, NEVER).is_err(), "of another app");
        b.arrives("com.chat", Some(0), Duration::ZERO, NEVER).unwrap();
        // all gone, and a new connection
        p.get().take(other);
        p.get().cut();
        wait_for("back", || p.get().opened == 2 && b.calling().is_some());
        assert_eq!(number(&b), 2);
        b.arrives("Bank", Some(1), Duration::ZERO, NEVER).unwrap();
        assert!(b.arrives("Bank", None, 60 * MS, NEVER).is_err(), "without a number only from now on");
        p.notify(note("com.chat", "c", ""));
        wait_for("it goes on", || number(&b) == 3);
        assert!(p.read_out().is_empty());
    }

    #[test]
    fn it_counts_at_once_and_whether_or_not_its_app_gets_known() {
        let p = Phone::new();
        let b = p.inbox();
        assert_eq!(number(&b), 0);
        p.get().hush = true;
        for n in 1..=3 {
            let uid = p.notify(note("com.chat", "a", ""));
            wait_for("the event alone", || b.arrived().unwrap().number == n);
            p.get().take(uid);
        }
        assert!(b.list().is_empty(), "nobody knows of which app");
        assert!(b.arrives("Chat", Some(0), 60 * MS, NEVER).is_err());
        p.get().hush = false;
        p.notify(note("com.chat", "b", ""));
        b.arrives("Chat", Some(3), 3000 * MS, NEVER).unwrap();
        assert_eq!(b.arrived().unwrap().number, 4);
    }

    #[test]
    fn it_counts_while_the_phone_takes_its_time_with_an_answer() {
        let p = Phone::new();
        let b = p.inbox();
        assert_eq!(number(&b), 0);
        p.get().slow_answers = 1500 * MS;
        p.notify(note("com.chat", "a", ""));
        wait_for("the first", || b.arrived().unwrap().number == 1);
        let t = Instant::now();
        p.notify(note("com.chat", "b", ""));
        wait_for("the second", || b.arrived().unwrap().number == 2);
        assert!(t.elapsed() < 1000 * MS, "the write was still out");
        b.arrives("Chat", Some(1), 5000 * MS, NEVER).unwrap();
    }

    #[test]
    fn how_far_it_is_cannot_be_told_while_the_phone_is_telling() {
        let p = Phone::new();
        for _ in 0..20 {
            p.notify(note("com.chat", "a", ""));
        }
        p.get().hush = true;
        let b = p.inbox();
        assert_eq!(b.arrived(), None);
        p.get().hush = false;
        assert_eq!(number(&b), 0, "the lost answer was given up");
        p.get().sharing = false;
        p.get().cut();
        wait_for("not connected", || b.arrived().is_none());
    }

    #[test]
    fn a_name_of_two_apps_reads_neither() {
        let p = Phone::new();
        p.notify(note("com.two.a", "a", ""));
        p.notify(note("com.two.b", "b", ""));
        let b = p.inbox();
        b.overview().unwrap();
        let e = b.read("Two", NEVER).err().unwrap();
        assert_eq!((e.code, e.closest.len()), (Code::AmbiguousTarget, 2));
        assert!(p.read_out().is_empty());
        assert_eq!(b.read("com.two.b", NEVER).unwrap().notifications[0].title, "b");
        assert_eq!(p.read_out(), ["com.two.b"]);
    }

    #[test]
    fn a_phone_that_does_not_read_out_is_said_so() {
        let p = Phone::new();
        p.notify(note("com.chat", "Ann", "hi"));
        p.get().mute = true;
        let b = p.inbox();
        let r = b.read("Chat", NEVER).unwrap();
        assert_eq!((r.unread, r.notifications.len()), (1, 0));
        p.get().mute = false;
        assert_eq!(b.read("Chat", NEVER).unwrap().notifications.len(), 1, "asked again");
    }

    #[test]
    fn a_reconnect_keeps_what_was_read_and_presses_nothing_again() {
        let p = Phone::new();
        p.notify(note("com.chat", "Ann", "hi"));
        let b = p.inbox();
        let id = b.read("Chat", NEVER).unwrap().notifications[0].id;
        p.get().cut();
        wait_for("back", || p.get().opened == 2 && b.calling().is_some() && b.list().len() == 1);
        let n = b.read("Chat", NEVER).unwrap().notifications;
        assert_eq!((n.len(), n[0].title.as_str()), (1, "Ann"));
        assert!(b.press(id, "Löschen", true).is_err(), "an old id");
        assert!(p.get().pressed.is_empty());
    }

    #[test]
    fn a_button_needs_its_exact_label_and_a_yes() {
        let p = Phone::new();
        let uid = p.notify(Note { positive: "Antworten", ..note("com.chat", "Ann", "hi") });
        let twins = p.notify(Note { positive: "OK", negative: "OK", ..note("com.chat", "Bob", "yo") });
        let b = p.inbox();
        b.overview().unwrap();
        let there = b.list();
        assert!(b.press(there[0].id, "Löschen", true).unwrap_err().detail.contains("name its app"));
        let n = b.read("Chat", NEVER).unwrap().notifications;
        let id = |t: &str| n.iter().find(|n| n.title == t).unwrap().id;
        assert_eq!(b.press(id("Ann"), "Clear", true).unwrap_err().code, Code::BadRequest);
        assert_eq!(b.press(id("Ann"), "Löschen", false).unwrap_err().code, Code::NotPermitted);
        assert_eq!(b.press(id("Bob"), "OK", true).unwrap_err().code, Code::NotPermitted);
        assert!(p.get().pressed.is_empty());
        assert_eq!(b.press(id("Ann"), "Löschen", true).unwrap(), Pressed::Gone);
        assert_eq!(p.get().pressed, [(uid, false)]);
        assert_ne!(uid, twins);
    }

    #[test]
    fn what_a_positive_button_did_nobody_knows() {
        let p = Phone::new();
        p.notify(Note { positive: "Antworten", reacts: Reacts::Not, ..note("com.chat", "Ann", "hi") });
        let b = p.inbox();
        let id = b.read("Chat", NEVER).unwrap().notifications[0].id;
        assert_eq!(b.press(id, "Antworten", true).unwrap(), Pressed::Sent);
        let e = b.press(id, "Löschen", true).unwrap_err();
        assert!(!e.retryable && e.detail.contains("Look before"));
    }

    #[test]
    fn a_call_that_never_ends_counts_for_a_while_only() {
        let p = Phone::new();
        let b = p.inbox();
        p.notify(Note { category: 1, ..note("com.phone", "Somebody", "") });
        wait_for("it rings", || b.calling() == Some(true));
        std::thread::sleep(1050 * MS);
        assert_eq!(b.calling(), Some(false));
        assert_eq!(b.list().len(), 1, "though the phone still lists it");
        p.notify(Note { category: 1, ..note("com.phone", "Another", "") });
        wait_for("the next one rings", || b.calling() == Some(true));
    }

    #[test]
    fn a_call_is_known_without_reading_who_calls() {
        let p = Phone::new();
        let b = p.inbox();
        assert_eq!(b.calling(), Some(false));
        let uid = p.notify(Note { category: 1, positive: "Annehmen", negative: "Ablehnen", ..note("com.phone", "Somebody", "") });
        wait_for("it rings", || b.calling() == Some(true));
        assert!(p.read_out().is_empty());
        let n = &b.list()[0];
        assert_eq!((n.category.as_str(), n.title.as_str(), n.pre_existing), (INCOMING_CALL, "", false));
        p.get().take(uid);
        wait_for("it is over", || b.calling() == Some(false));
        assert!(p.get().pressed.is_empty());
    }
}

mod codes {
    use super::*;

    #[test]
    fn the_newest_of_the_named_app_and_of_no_other() {
        let p = Phone::new();
        p.notify(note("com.chat", "Shop", "Your code is 111111"));
        let b = p.inbox();
        assert_eq!(b.code("Chat", 60 * MS, NEVER).unwrap_err().code, Code::WaitTimeout, "one from before the connection");
        p.notify(note("com.bank", "Bank", "Your code is 999999"));
        p.notify(note("com.chat", "Shop", "Your code is 222222"));
        std::thread::sleep(20 * MS);
        p.notify(note("com.chat", "Shop", "Your code is 333333"));
        wait_for("all came", || b.list().len() == 4);
        let c = b.code("Chat", 1000 * MS, NEVER).unwrap();
        assert_eq!((c.code.as_str(), c.app.as_str()), ("333333", "Chat"));
        assert!(c.age < Duration::from_secs(5));
        assert!(!format!("{c:?}").contains("333333"));
        assert!(!p.read_out().contains(&"com.bank"));
    }

    #[test]
    fn an_old_one_is_none() {
        let p = Phone::new();
        let b = p.inbox();
        p.notify(note("com.chat", "Shop", "Your code is 222222"));
        assert_eq!(b.code("Chat", 1000 * MS, NEVER).unwrap().code, "222222");
        std::thread::sleep(1250 * MS);
        assert_eq!(b.code("Chat", 60 * MS, NEVER).unwrap_err().code, Code::WaitTimeout);
    }

    #[test]
    fn two_senders_are_no_answer_and_no_digits() {
        let p = Phone::new();
        let b = p.inbox();
        b.allow("com.chat").unwrap();
        p.notify(note("com.chat", "Shop", "Your code is 222222"));
        p.notify(note("com.chat", "Club", "Your code is 444444"));
        wait_for("both came", || b.list().iter().filter(|n| !n.title.is_empty()).count() == 2);
        let e = b.code("Chat", 100 * MS, NEVER).unwrap_err();
        assert_eq!(e.code, Code::AmbiguousTarget);
        assert!(e.detail.contains("2 different senders"));
        let all = format!("{e:?}");
        assert!(["222222", "444444", "Shop", "Club"].iter().all(|s| !all.contains(s)));
    }

    #[test]
    fn one_that_comes_later_or_is_gone_already() {
        let p = Phone::new();
        let b = p.inbox();
        let q = p.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(60 * MS);
            q.notify(note("com.chat", "Shop", "lunch at 12?"));
            q.notify(note("com.chat", "Shop", "Your code is 555555"))
        });
        assert_eq!(b.code("com.chat", 3000 * MS, NEVER).unwrap().code, "555555");
        let uid = t.join().unwrap();
        p.get().take(uid);
        wait_for("it goes", || b.list().len() == 1);
        assert_eq!(b.code("Chat", 100 * MS, NEVER).unwrap().code, "555555", "the user looked at it");
        b.forget("Chat").unwrap();
        assert!(b.code("Chat", 60 * MS, NEVER).is_err());
    }
}

mod clearing {
    use super::*;

    fn full() -> Phone {
        let p = Phone::new();
        for i in 0..5 {
            p.notify(note("com.chat", &format!("n{i}"), "text"));
        }
        p.notify(Note { negative: "Abmelden", ..note("com.chat", "odd", "") });
        p.notify(Note { negative: "", ..note("com.chat", "fixed", "") });
        p.notify(note("com.bank", "other", ""));
        p
    }

    #[test]
    fn labels_first_then_only_that_label_with_a_yes() {
        let p = full();
        let b = p.inbox();
        let mut c = b.clearing("Chat", NEVER).unwrap();
        let labels = std::mem::take(&mut c.labels);
        let mut n: Vec<_> = labels.iter().map(|l| (l.0.as_str(), l.1.len())).collect();
        n.sort();
        assert_eq!(n, [("Abmelden", 1), ("Löschen", 5)]);
        assert_eq!(c, Clearing { app: "Chat".into(), labels: Vec::new(), without: 1 });
        assert!(p.get().asked.iter().all(|a| a[0] != 0 || !a[5..].contains(&wire::TITLE)), "neither title nor text");
        assert_eq!(b.clear("Chat", "Löschen", &named(&b), false, NEVER).unwrap_err().code, Code::NotPermitted);
        let e = b.clear("Chat", "Clear", &named(&b), true, NEVER).unwrap_err();
        assert_eq!((e.code, e.closest.len()), (Code::BadRequest, 2));
        assert!(p.get().pressed.is_empty());
        let r = b.clear("Chat", "Löschen", &named(&b), true, NEVER).unwrap();
        assert_eq!(r, Cleared { cleared: 5, ..Cleared::default() });
        assert!(p.get().pressed.iter().all(|x| !x.1));
        assert_eq!(p.get().notes.iter().map(|n| n.title.as_str()).collect::<Vec<_>>(), ["odd", "fixed", "other"]);
        assert_eq!(b.clear("Chat", "Löschen", &named(&b), true, NEVER).unwrap_err().code, Code::BadRequest, "nothing left");
    }

    /// What the user is asked about.
    fn named(b: &AncsInbox) -> Vec<u32> {
        b.clearing("Chat", NEVER).unwrap().labels.into_iter().find(|l| l.0 == "Löschen").map_or_else(Vec::new, |l| l.1)
    }

    #[test]
    fn only_what_was_named_and_says_the_same() {
        let p = full();
        let b = p.inbox();
        let ids = named(&b);
        assert_eq!(ids.len(), 5);
        p.notify(note("com.chat", "late", "nobody was asked about it"));
        p.get().change("n1", "now it says something else");
        wait_for("both came", || b.list().len() == 9 && b.arrived().unwrap().number == 2);
        let c = b.clear("Chat", "Löschen", &ids, true, NEVER).unwrap();
        assert_eq!(c, Cleared { cleared: 4, vanished: 1, left: 2, ..Cleared::default() });
        let left: Vec<_> = p.get().notes.iter().map(|n| n.title.clone()).collect();
        assert_eq!(left, ["n1", "odd", "fixed", "other", "late"]);
    }

    #[test]
    fn a_button_is_not_pressed_on_another_text() {
        let p = Phone::new();
        p.notify(Note { positive: "Bezahlen", ..note("com.chat", "Ann", "5 Euro") });
        let b = p.inbox();
        let id = b.read("Chat", NEVER).unwrap().notifications[0].id;
        assert_eq!(b.press(id, "Bezahlen", false).unwrap_err().code, Code::NotPermitted);
        p.get().change("Ann", "900 Euro");
        wait_for("the change", || b.arrived().unwrap().number == 1);
        assert_eq!(b.press(id, "Bezahlen", true).unwrap_err().code, Code::BadRequest);
        assert!(p.get().pressed.is_empty());
        let now = b.read("Chat", NEVER).unwrap().notifications;
        assert!(now[0].id != id && now[0].message == "900 Euro");
        assert_eq!(b.press(now[0].id, "Bezahlen", true).unwrap(), Pressed::Sent);
    }

    /// Clears five of which the third (they go newest first) reacts so.
    fn third(r: Reacts) -> (Phone, AncsInbox, Cleared) {
        let p = full();
        p.get().notes.iter_mut().find(|n| n.title == "n2").unwrap().reacts = r;
        let b = p.inbox();
        let c = b.clear("Chat", "Löschen", &named(&b), true, NEVER).unwrap();
        (p, b, c)
    }

    #[test]
    fn a_refusal_is_counted_and_passed_over() {
        let (p, _b, c) = third(Reacts::Refuses);
        assert_eq!(c, Cleared { cleared: 4, refused: 1, left: 1, ..Cleared::default() });
        assert_eq!(p.get().pressed.len(), 5);
    }

    #[test]
    fn no_removal_is_no_success_and_ends_it() {
        for r in [Reacts::Not, Reacts::Silent] {
            let (p, _b, c) = third(r);
            assert_eq!(c, Cleared { cleared: 2, not_confirmed: 1, left: 3, stopped: Some(Stopped::NotConfirmed), ..Cleared::default() });
            assert_eq!(p.get().pressed.len(), 3, "each once");
        }
    }

    #[test]
    fn a_drop_ends_it_and_nothing_goes_on_afterwards() {
        let (p, b, c) = third(Reacts::Drops);
        assert_eq!((c.cleared, c.not_confirmed, c.stopped), (2, 1, Some(Stopped::Lost)));
        wait_for("back", || p.get().opened == 2 && b.calling().is_some() && b.list().len() == 6);
        std::thread::sleep(50 * MS);
        assert_eq!(p.get().pressed.len(), 3);
    }

    #[test]
    fn a_call_stops_it_and_is_left_alone() {
        let (p, _b, c) = third(Reacts::Rings);
        // the call can come a moment after the next press
        assert_eq!(c.stopped, Some(Stopped::Call));
        assert!((3..=4).contains(&c.cleared));
        assert!(p.get().notes.iter().any(|n| n.category == 1));
    }

    #[test]
    fn cancelled_before_the_next_one() {
        let p = full();
        let b = p.inbox();
        let q = p.clone();
        let c = b.clear("Chat", "Löschen", &named(&b), true, &move || !q.get().pressed.is_empty()).unwrap();
        assert_eq!((c.cleared, c.left, c.stopped), (1, 4, Some(Stopped::Cancelled)));
    }
}

mod sharing_off {
    use super::*;

    #[test]
    fn everything_says_so_at_once_and_it_starts_by_itself() {
        let p = Phone::new();
        p.notify(note("com.chat", "Ann", "hi"));
        p.get().sharing = false;
        let b = p.inbox();
        assert_eq!(b.state(), Tri::Off);
        assert_eq!(b.calling(), None, "nobody knows");
        assert_eq!(b.arrived(), None);
        let t = Instant::now();
        let long = Duration::from_secs(60);
        let errors = [
            b.overview().err(),
            b.read("Chat", NEVER).err(),
            b.next("Chat", &|_| true, long, NEVER).err(),
            b.arrives("Chat", None, long, NEVER).err(),
            b.code("Chat", long, NEVER).err(),
            b.press(1, "x", true).err(),
            b.clearing("Chat", NEVER).err(),
            b.clear("Chat", "x", &[1], true, NEVER).err(),
        ];
        assert!(errors.iter().all(|e| e.as_ref().is_some_and(|e| e.code == Code::NotificationsOff && e.user_action.is_some())));
        assert!(t.elapsed() < Duration::from_secs(1));
        assert!(b.list().is_empty() && p.get().asked.is_empty());
        p.get().sharing = true;
        wait_for("the switch is noticed", || b.state() == Tri::On);
        assert_eq!(b.read("Chat", NEVER).unwrap().notifications.len(), 1);
    }

    #[test]
    fn the_player_goes_on_without_notifications() {
        let p = Phone::new();
        p.get().sharing = false;
        p.get().media = true;
        let b = p.start(Options { media: true });
        wait_for("told", || b.state() == Tri::Off);
        assert_eq!(b.playing(NEVER).unwrap().player.as_deref(), Some("Tunes"));
        p.get().sharing = true;
        b.retry();
        wait_for("on", || b.state() == Tri::On);
        assert_eq!(p.get().opened, 1, "on the same connection");
        assert!(b.playing(NEVER).is_ok());
        assert!(p.get().commands.is_empty());
    }
}

mod media {
    use super::*;
    use phone::{PlayState as Is, Played};

    fn with(playing: Option<bool>) -> (Phone, AncsInbox) {
        let p = Phone::new();
        (p.get().media, p.get().playing) = (true, playing);
        let b = p.start(Options { media: true });
        wait_for("the player is watched", || p.get().watches.len() == 2);
        std::thread::sleep(10 * MS);
        (p, b)
    }

    #[test]
    fn off_unless_asked_for() {
        let p = Phone::new();
        p.get().media = true;
        let b = p.inbox();
        assert_eq!(b.playing(NEVER).unwrap_err().code, Code::NotPermitted);
        assert_eq!(b.player(Play::Pause, None, true, NEVER).unwrap_err().code, Code::NotPermitted);
        let s = p.get();
        assert!(!s.subscribed.contains("ams") && s.watches.is_empty() && s.commands.is_empty());
    }

    #[test]
    fn play_and_pause_are_two_commands() {
        let (p, b) = with(Some(false));
        assert_eq!(b.player(Play::Play, None, false, NEVER).unwrap_err().code, Code::NotPermitted);
        assert_eq!(b.player(Play::Pause, None, false, NEVER).unwrap().done, Played::Already);
        assert!(p.get().commands.is_empty());
        let o = b.player(Play::Play, Some("Tunes"), true, NEVER).unwrap();
        assert_eq!((o.done, o.state), (Played::Yes, Some(Is::Playing)));
        assert_eq!(b.player(Play::Play, None, true, NEVER).unwrap().done, Played::Already);
        assert_eq!(b.player(Play::Pause, None, false, NEVER).unwrap().state, Some(Is::Paused));
        assert_eq!(p.get().commands, [0, 1]);
    }

    #[test]
    fn connecting_looking_and_the_phone_s_own_changes_send_nothing() {
        let (p, b) = with(Some(false));
        for i in 1..=5 {
            assert_eq!(b.playing(NEVER).unwrap().title, "Song");
            p.get().send(Ev::Changed);
            p.get().cut();
            wait_for("back", || p.get().opened == i + 1 && p.get().watches.len() == 2);
        }
        p.get().same = false;
        p.get().send(Ev::Changed);
        std::thread::sleep(50 * MS);
        assert!(b.playing(NEVER).is_ok());
        assert_eq!(p.get().opened, 6, "the notifications stayed connected");
        assert!(p.get().commands.is_empty());
        assert_eq!(p.get().playing, Some(false));
    }

    #[test]
    fn no_player_or_no_state_no_command() {
        for (player, playing) in [("", None), ("", Some(false)), ("Tunes", None)] {
            let p = Phone::new();
            (p.get().media, p.get().player, p.get().playing) = (true, player, playing);
            let b = p.start(Options { media: true });
            wait_for("watched", || p.get().watches.len() == 2);
            std::thread::sleep(10 * MS);
            for w in [Play::Play, Play::Pause, Play::Next, Play::Previous] {
                assert!(b.player(w, None, true, NEVER).is_err(), "{player} {playing:?} {w:?}");
            }
            assert!(p.get().commands.is_empty());
        }
    }

    #[test]
    fn a_phone_without_the_service() {
        let p = Phone::new();
        p.notify(note("com.chat", "Ann", "hi"));
        let b = p.start(Options { media: true });
        assert!(b.playing(NEVER).unwrap_err().detail.contains("doesn't offer"));
        assert_eq!(b.read("Chat", NEVER).unwrap().notifications.len(), 1);
        p.get().media = true;
        p.get().send(Ev::Changed);
        wait_for("it turned up", || b.playing(NEVER).is_ok());
        assert_eq!(p.get().opened, 1);
    }

    #[test]
    fn a_drop_after_the_command_is_not_done_and_not_repeated() {
        let (p, b) = with(Some(false));
        p.get().drop_on_command = true;
        let o = b.player(Play::Play, None, true, NEVER).unwrap();
        assert_eq!(o.done, Played::NotConfirmed);
        p.get().drop_on_command = false;
        wait_for("back", || p.get().opened == 2 && p.get().watches.len() == 2);
        std::thread::sleep(50 * MS);
        assert_eq!(p.get().commands, [0], "never again");
    }

    #[test]
    fn a_deaf_player_is_not_confirmed() {
        let (p, b) = with(Some(true));
        p.get().deaf = true;
        assert_eq!(b.player(Play::Pause, None, false, NEVER).unwrap().done, Played::NotConfirmed);
        assert_eq!(p.get().commands, [1]);
    }

    #[test]
    fn the_volume_stops_when_it_is_cancelled() {
        let (p, b) = with(Some(true));
        let o = b.player(Play::Volume(0.2), None, false, NEVER).unwrap();
        assert_eq!((o.done, o.volume), (Played::Yes, Some(0.1875)));
        assert_eq!(p.get().commands, [6; 5]);
        assert!(b.player(Play::Volume(1.0), None, false, NEVER).is_err(), "loud needs a yes");
        assert_eq!(b.player(Play::Volume(1.0), None, true, &|| true).unwrap_err().code, Code::Cancelled);
        assert_eq!(p.get().commands.len(), 5);
        // half way up
        p.get().slow = 40 * MS;
        let q = p.clone();
        assert!(b.player(Play::Volume(1.0), None, true, &move || q.get().commands.len() > 6).is_err());
        let n = p.get().commands.len();
        std::thread::sleep(200 * MS);
        assert!(p.get().commands.len() <= n + 1 && p.get().volume < 0.6, "the one under way at most");
    }

    #[test]
    fn nothing_goes_to_the_player_while_the_phone_rings() {
        let (p, b) = with(Some(false));
        p.notify(Note { category: 1, ..note("com.phone", "Somebody", "") });
        wait_for("it rings", || b.calling() == Some(true));
        assert_eq!(b.player(Play::Play, None, true, NEVER).unwrap_err().code, Code::Interrupted);
        assert!(p.get().commands.is_empty());
    }

    #[test]
    fn both_services_at_once() {
        let (p, b) = with(Some(true));
        std::thread::scope(|s| {
            s.spawn(|| (0..50).for_each(|i| {
                p.notify(note("com.chat", &format!("n{i}"), "text"));
            }));
            for _ in 0..10 {
                assert_eq!(b.player(Play::Pause, None, false, NEVER).unwrap().done, Played::Yes);
                assert_eq!(b.player(Play::Play, None, true, NEVER).unwrap().done, Played::Yes);
            }
        });
        assert_eq!(b.read("Chat", NEVER).unwrap().notifications.len(), 50);
        assert_eq!(p.get().commands.len(), 20);
    }
}
