//! The ANCS conversation without any Bluetooth: one Control Point command in flight, its answer
//! put together, app names resolved once. The driver feeds bytes in and writes what comes out.
//!
//! The phone is first asked only which app a notification is from. Its title and text are asked
//! for only if somebody named that app, so those of other apps never reach this PC.

use std::collections::{HashMap, VecDeque};
use std::fmt;

use super::wire::{self, Attrs, Depth, Event, Reassembler, Response};

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Record {
    pub uid: u32,
    pub flags: u8,
    pub category: u8,
    pub modified: bool,
    /// Which of the fields below were asked for.
    pub depth: Depth,
    /// Somebody asked for more of one that is there already: no news.
    pub quiet: bool,
    pub app_id: String,
    pub app: String,
    pub title: String,
    pub subtitle: String,
    pub message: String,
    pub date: String,
    pub positive: String,
    pub negative: String,
}

/// Without what the notification says, so that no log can hold it.
impl fmt::Debug for Record {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Record({} of {}, {:?})", self.uid, self.app_id, self.depth)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Out {
    Arrived(Record),
    Removed(u32),
    /// More of this one was asked for in vain.
    Unread(u32),
    /// Bundle id and name of an app.
    Named(String, String),
    /// The action with this ticket was taken by the phone, or why not.
    Acted(u64, Result<(), String>),
}

#[derive(Debug, Default)]
pub struct Step {
    /// The next Control Point command. At most one is out at a time.
    pub write: Option<Vec<u8>>,
    pub out: Vec<Out>,
}

#[derive(Debug)]
enum Job {
    /// From which app is it?
    Fetch(Event),
    Name(Record),
    More(Record, Depth),
    Act { uid: u32, positive: bool, ticket: u64 },
}

impl Job {
    /// The notification it reads.
    fn reads(&self) -> Option<u32> {
        match self {
            Job::Fetch(e) => Some(e.uid),
            Job::Name(r) | Job::More(r, _) => Some(r.uid),
            Job::Act { .. } => None,
        }
    }
}

/// A phone with this many waiting has more than the inbox keeps.
const QUEUE_MAX: usize = 400;

#[derive(Default)]
pub struct Engine {
    names: HashMap<String, String>,
    /// What may be asked, by bundle id or name of the app in lower case.
    wants: HashMap<String, Depth>,
    queue: VecDeque<Job>,
    flying: Option<Job>,
    /// The phone took back what the command in flight reads.
    gone: bool,
    parts: Reassembler,
    beats: u64,
}

impl Engine {
    /// `names`: bundle ids to app names known from before. `wants`: see [`Engine::want`].
    pub fn new(names: HashMap<String, String>, wants: impl IntoIterator<Item = (String, Depth)>) -> Engine {
        Engine { names, wants: wants.into_iter().collect(), ..Engine::default() }
    }

    pub fn know(&mut self, app_id: String, name: String) {
        self.names.insert(app_id, name);
    }

    /// From now on this much is asked of notifications of the app with this bundle id or name (lower case).
    pub fn want(&mut self, app: &str, depth: Depth) {
        if depth == Depth::App {
            self.wants.remove(app);
        } else {
            self.wants.insert(app.into(), depth);
        }
    }

    /// Asks for more of a notification that is there.
    pub fn more(&mut self, r: Record, depth: Depth) -> Step {
        if !self.queue.iter().chain(&self.flying).any(|j| matches!(j, Job::More(q, d) if q.uid == r.uid && *d >= depth)) {
            self.queue.push_front(Job::More(Record { quiet: true, ..r }, depth));
        }
        self.pump(Step::default())
    }

    /// The command in flight is answered over the Data Source; an action is done once written.
    pub fn awaits_answer(&self) -> bool {
        self.flying.as_ref().is_some_and(|j| j.reads().is_some())
    }

    /// Changes with every sign that the command in flight gets on.
    pub fn beats(&self) -> u64 {
        self.beats
    }

    /// Nothing is left to be asked.
    pub fn idle(&self) -> bool {
        self.flying.is_none() && self.queue.is_empty()
    }

    pub fn source(&mut self, bytes: &[u8]) -> Step {
        let mut s = Step::default();
        let Some(e) = Event::parse(bytes) else { return s };
        // what is queued for it is out of date either way
        self.queue.retain(|j| j.reads() != Some(e.uid));
        if e.removed() {
            self.gone |= self.flying.as_ref().and_then(Job::reads) == Some(e.uid);
            s.out.push(Out::Removed(e.uid));
        } else {
            // the live one first: old ones come in dozens on every connect
            let live = |e: &Event| e.flags & Event::PRE_EXISTING == 0;
            let at = if live(&e) { self.queue.iter().position(|j| matches!(j, Job::Fetch(q) if !live(q))) } else { None };
            self.queue.insert(at.unwrap_or(self.queue.len()), Job::Fetch(e));
            if self.queue.len() > QUEUE_MAX {
                self.queue.pop_back();
            }
        }
        self.pump(s)
    }

    pub fn data(&mut self, bytes: &[u8]) -> Step {
        let mut s = Step::default();
        let was = self.parts.got();
        let got = self.parts.push(bytes);
        self.beats += (self.parts.got() != was) as u64;
        match got {
            Ok(None) => return s,
            Err(_) => return self.failed("an answer without an end"),
            Ok(Some(r)) => match (r, self.flying.take()) {
                (Response::Notification { attrs, .. }, Some(Job::Fetch(e))) => self.found(read(event(e), &attrs, Depth::App), &mut s),
                (Response::Notification { attrs, .. }, Some(Job::More(r, d))) => self.arrived(read(r, &attrs, d), &mut s),
                (Response::App { attrs, .. }, Some(Job::Name(r))) => self.named(r, attrs.get(wire::DISPLAY_NAME), &mut s),
                (_, flying) => {
                    self.flying = flying;
                    return s;
                }
            },
        }
        self.pump(s)
    }

    /// The command in flight reached the phone.
    pub fn written(&mut self) -> Step {
        let mut s = Step::default();
        if self.awaits_answer() {
            return s;
        }
        if let Some(Job::Act { ticket, .. }) = self.flying.take() {
            s.out.push(Out::Acted(ticket, Ok(())));
        }
        self.pump(s)
    }

    /// The phone refused the command in flight, or never answered it.
    pub fn failed(&mut self, why: &str) -> Step {
        let mut s = Step::default();
        match self.flying.take() {
            Some(Job::Act { ticket, .. }) => s.out.push(Out::Acted(ticket, Err(why.into()))),
            // the bundle id stands in for the name
            Some(Job::Name(r)) => self.named(r, "", &mut s),
            Some(Job::More(r, _)) if r.quiet => s.out.push(Out::Unread(r.uid)),
            // that it is there is known, and from which app
            Some(Job::More(r, _)) => self.arrived(r, &mut s),
            // removed before it was read
            Some(Job::Fetch(_)) | None => {}
        }
        self.pump(s)
    }

    pub fn act(&mut self, uid: u32, positive: bool, ticket: u64) -> Step {
        self.queue.push_front(Job::Act { uid, positive, ticket });
        self.pump(Step::default())
    }

    fn found(&mut self, mut r: Record, s: &mut Step) {
        if r.app_id.is_empty() {
            self.arrived(r, s);
        } else if let Some(n) = self.names.get(&r.app_id) {
            r.app = n.clone();
            self.wanted(r, s);
        } else {
            self.queue.push_front(Job::Name(r));
        }
    }

    fn named(&mut self, mut r: Record, name: &str, s: &mut Step) {
        r.app = if name.is_empty() { r.app_id.clone() } else { name.into() };
        self.names.insert(r.app_id.clone(), r.app.clone());
        s.out.push(Out::Named(r.app_id.clone(), r.app.clone()));
        self.wanted(r, s);
    }

    fn wanted(&mut self, r: Record, s: &mut Step) {
        let of = |k: &str| self.wants.get(&k.to_lowercase()).copied().unwrap_or_default();
        let depth = of(&r.app_id).max(of(&r.app));
        if depth > r.depth && !self.gone {
            self.queue.push_front(Job::More(r, depth));
        } else {
            self.arrived(r, s);
        }
    }

    fn arrived(&mut self, r: Record, s: &mut Step) {
        if !std::mem::take(&mut self.gone) {
            s.out.push(Out::Arrived(r));
        }
    }

    fn pump(&mut self, mut s: Step) -> Step {
        if self.flying.is_some() {
            return s;
        }
        self.gone = false;
        if let Some(job) = self.queue.pop_front() {
            self.beats += 1;
            s.write = Some(match &job {
                Job::Fetch(e) => {
                    self.parts.notification(e.uid, Depth::App);
                    wire::get_notification(e.uid, Depth::App)
                }
                Job::Name(r) => {
                    self.parts.app(&r.app_id);
                    wire::get_app(&r.app_id)
                }
                Job::More(r, d) => {
                    self.parts.notification(r.uid, *d);
                    wire::get_notification(r.uid, *d)
                }
                Job::Act { uid, positive, .. } => wire::perform(*uid, *positive),
            });
            self.flying = Some(job);
        }
        s
    }
}

fn event(e: Event) -> Record {
    Record { uid: e.uid, flags: e.flags, category: e.category, modified: e.kind == 1, ..Record::default() }
}

fn read(r: Record, a: &Attrs, depth: Depth) -> Record {
    let s = |id| a.get(id).to_string();
    Record {
        depth,
        app_id: s(wire::APP_ID),
        title: s(wire::TITLE),
        subtitle: s(wire::SUBTITLE),
        message: s(wire::MESSAGE),
        date: s(wire::DATE),
        positive: s(wire::POSITIVE_LABEL),
        negative: s(wire::NEGATIVE_LABEL),
        ..r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ancs::wire::tests::{app, notification};
    use Depth::*;

    fn src(kind: u8, flags: u8, uid: u8) -> [u8; 8] {
        [kind, flags, 4, 1, uid, 0, 0, 0]
    }

    fn arrived(s: &Step) -> Vec<(u32, &str, &str)> {
        s.out.iter().filter_map(|o| if let Out::Arrived(r) = o { Some((r.uid, r.app.as_str(), r.title.as_str())) } else { None }).collect()
    }

    fn engine(wants: &[(&str, Depth)]) -> Engine {
        Engine::new(HashMap::new(), wants.iter().map(|(a, d)| (a.to_string(), *d)))
    }

    fn of(uid: u32) -> Vec<u8> {
        notification(uid, App, "", "", "")
    }

    #[test]
    fn an_app_that_nobody_named_is_asked_for_nothing_but_its_name() {
        let mut e = engine(&[]);
        assert_eq!(e.source(&src(0, 0, 1)).write, Some(wire::get_notification(1, App)));
        assert!(e.source(&src(0, 0, 2)).write.is_none(), "one command at a time");
        let s = e.data(&notification(1, App, "com.x", "", ""));
        assert_eq!(s.write, Some(wire::get_app("com.x")));
        assert!(s.out.is_empty());
        let s = e.data(&app("com.x", "X"));
        assert_eq!(arrived(&s), [(1, "X", "")]);
        assert!(s.out.contains(&Out::Named("com.x".into(), "X".into())));
        assert_eq!(s.write, Some(wire::get_notification(2, App)));
        let s = e.data(&notification(2, App, "com.x", "", ""));
        assert_eq!(arrived(&s), [(2, "X", "")]);
        assert!(s.write.is_none() && e.idle());
    }

    #[test]
    fn a_named_app_is_read_by_id_or_name() {
        for who in ["com.x", "x"] {
            let mut e = engine(&[(who, Text)]);
            e.source(&src(0, 0, 1));
            e.data(&notification(1, App, "com.x", "", ""));
            let s = e.data(&app("com.x", "X"));
            assert!(arrived(&s).is_empty(), "delivered once, with its text");
            assert_eq!(s.write, Some(wire::get_notification(1, Text)));
            assert_eq!(arrived(&e.data(&notification(1, Text, "com.x", "Hi", ""))), [(1, "X", "Hi")]);
            e.want(who, App);
            e.source(&src(0, 0, 2));
            assert_eq!(arrived(&e.data(&notification(2, App, "com.x", "", ""))), [(2, "X", "")]);
        }
    }

    #[test]
    fn more_of_one_that_is_there_is_no_news() {
        let mut e = engine(&[]);
        let r = Record { uid: 5, app_id: "com.x".into(), app: "X".into(), ..Record::default() };
        assert_eq!(e.more(r.clone(), Labels).write, Some(wire::get_notification(5, Labels)));
        assert!(e.more(r.clone(), Labels).write.is_none());
        let s = e.data(&notification(5, Labels, "com.x", "", ""));
        assert!(matches!(&s.out[..], [Out::Arrived(r)] if r.quiet && r.depth == Labels && r.positive == "Reply" && r.app == "X"));
        assert!(e.idle(), "asked once");
        e.more(r, Text);
        assert_eq!(e.failed("0xA2").out, [Out::Unread(5)]);
    }

    #[test]
    fn live_ones_overtake_the_old_ones() {
        let mut e = engine(&[]);
        for uid in 1..=3 {
            e.source(&src(0, 4, uid));
        }
        e.source(&src(0, 0, 9));
        assert_eq!(e.data(&of(1)).write, Some(wire::get_notification(9, App)));
    }

    #[test]
    fn one_removed_while_it_was_read_does_not_come_back() {
        let mut e = engine(&[("com.x", Text)]);
        e.know("com.x".into(), "X".into());
        e.source(&src(0, 0, 1));
        assert_eq!(e.source(&src(2, 0, 1)).out, [Out::Removed(1)]);
        let s = e.data(&notification(1, App, "com.x", "", ""));
        assert!(s.out.is_empty() && s.write.is_none());
        e.source(&src(0, 0, 2));
        e.data(&notification(2, App, "com.x", "", ""));
        e.source(&src(2, 0, 2));
        assert!(e.failed("0xA2").out.is_empty());
        // the mark is for that one only
        e.source(&src(0, 0, 3));
        assert_eq!(e.data(&notification(3, App, "com.x", "", "")).write, Some(wire::get_notification(3, Text)));
        assert_eq!(arrived(&e.data(&notification(3, Text, "com.x", "Yo", ""))), [(3, "X", "Yo")]);
    }

    #[test]
    fn a_late_answer_is_not_taken_for_the_next_one() {
        let mut e = engine(&[]);
        e.source(&src(0, 0, 1));
        e.source(&src(0, 0, 2));
        assert_eq!(e.failed("timed out").write, Some(wire::get_notification(2, App)));
        let beats = e.beats();
        let s = e.data(&of(1));
        assert!(s.out.is_empty() && s.write.is_none() && e.awaits_answer() && e.beats() == beats);
        assert_eq!(arrived(&e.data(&of(2))), [(2, "", "")]);
    }

    #[test]
    fn actions_go_first_and_end_when_written() {
        let mut e = engine(&[]);
        e.source(&src(0, 0, 1));
        e.source(&src(0, 0, 2));
        assert!(e.act(1, false, 77).write.is_none());
        let s = e.data(&of(1));
        assert_eq!(s.write, Some(wire::perform(1, false)));
        let s = e.written();
        assert_eq!(s.out, [Out::Acted(77, Ok(()))]);
        assert_eq!(s.write, Some(wire::get_notification(2, App)));
        assert!(e.written().out.is_empty(), "a fetch ends with its answer");
        e.data(&of(2));
        e.act(2, true, 78);
        assert_eq!(e.failed("0xA3").out, [Out::Acted(78, Err("0xA3".into()))]);
    }

    #[test]
    fn failures_move_on() {
        let mut e = engine(&[("com.y", Text)]);
        e.source(&src(0, 0, 1));
        e.source(&src(0, 0, 2));
        e.source(&src(2, 0, 2));
        assert!(e.failed("0xA2").write.is_none(), "2 was removed while it waited");
        e.source(&src(0, 0, 3));
        e.data(&notification(3, App, "com.y", "", ""));
        assert_eq!(e.failed("0xA1").write, Some(wire::get_notification(3, Text)), "the bundle id stands in for the name");
        assert_eq!(arrived(&e.failed("0xA1")), [(3, "com.y", "")], "that it is there is known");
        e.source(&src(0, 0, 4));
        assert!(e.data(&[9, 9]).write.is_none() && e.awaits_answer(), "garbage is no answer");
        assert!(e.source(&[1, 2]).write.is_none());
    }

    #[test]
    fn nothing_a_notification_says_gets_into_a_log() {
        let r = Record { title: "Secret".into(), message: "123456".into(), ..Record::default() };
        let s = format!("{r:?} {:?}", Out::Arrived(r.clone()));
        assert!(!s.contains("Secret") && !s.contains("123456"));
    }
}
