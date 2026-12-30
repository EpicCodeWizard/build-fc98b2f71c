//! What is kept of the phone's notifications, and which apps may be read.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use proto::{Code, Error, Notification, Result, Tri};

use crate::ancs::engine::Record;
use crate::ancs::wire::{category_name, Depth, Event};

/// `category` of a ringing call. Its actions answer and decline.
pub const INCOMING_CALL: &str = "incoming_call";
pub(super) const KEEP: usize = 200;

pub(super) struct Entry {
    pub n: Notification,
    pub depth: Depth,
    /// The phone's own id, good for one connection.
    pub uid: u32,
    pub session: u64,
    /// Order of arrival; 0 when it was there before this PC connected.
    pub seq: u64,
    /// When it arrived here. None: before this PC connected.
    pub at: Option<Instant>,
    pub flags: u8,
    pub category: u8,
    pub gone: bool,
    /// The phone was asked for more of it in vain.
    pub unread: bool,
    /// The phone says that it changed, and not yet to what.
    pub changing: bool,
}

impl Entry {
    pub fn call(&self) -> bool {
        self.category == Event::INCOMING_CALL
    }

    /// `who` is a bundle id or a name, in lower case.
    pub fn of(&self, who: &str) -> bool {
        same(&self.n.app_id, who) || same(&self.n.app, who)
    }

    /// Takes back all that was only read because somebody named the app.
    fn forget(&mut self) {
        self.depth = Depth::App;
        for s in [&mut self.n.title, &mut self.n.subtitle, &mut self.n.message, &mut self.n.date] {
            std::mem::take(s);
        }
        (self.n.positive, self.n.negative) = (None, None);
    }

    fn fill(&mut self, r: Record) {
        let old = self.n.pre_existing;
        (self.depth, self.flags, self.category, self.unread, self.changing) = (r.depth, r.flags, r.category, false, false);
        self.n = notification(self.n.id, r, old);
    }

    pub fn record(&self) -> Record {
        Record { uid: self.uid, flags: self.flags, category: self.category, app_id: self.n.app_id.clone(), app: self.n.app.clone(), ..Record::default() }
    }
}

fn same(a: &str, low: &str) -> bool {
    a.to_lowercase() == low
}

struct Grant {
    depth: Depth,
    /// None: until it is taken back.
    until: Option<Instant>,
}

/// The kept notifications, newest first. Ids are ours: the phone starts its own over on every
/// connection, and an old one would then name another notification.
#[derive(Default)]
pub(super) struct Kept {
    pub all: VecDeque<Entry>,
    pub session: u64,
    pub connected: bool,
    pub sharing: Tri,
    /// The phone is still telling what it shows.
    pub settling: bool,
    /// Bundle ids and names of apps.
    pub names: HashMap<String, String>,
    grants: HashMap<String, Grant>,
    last_id: u32,
    pub last_seq: u64,
    /// The phone still tells what it showed when it connected.
    pub telling: bool,
    /// How many came or changed, and when the last one did.
    pub number: u64,
    pub number_at: Option<Instant>,
    /// The numbers of this connection's notifications, by the phone's id.
    numbers: HashMap<u32, u64>,
    /// The number of each app's newest, by bundle id. The notification itself may be gone and forgotten.
    newest: HashMap<String, u64>,
}

impl Kept {
    pub fn connect(&mut self) {
        self.session += 1;
        self.connected = true;
        (self.settling, self.telling) = (true, true);
        self.numbers.clear();
        self.sharing = Tri::On;
        // the phone sends what it still shows again. Of the others only the text is worth something
        self.all.retain(|e| e.depth == Depth::Text);
    }

    /// The phone says that something happened to a notification. Counted here, as its app is known only later, if at all.
    pub fn event(&mut self, bytes: &[u8], now: Instant) {
        // whether a change shows a banner nobody tells, so every one counts
        let Some(e) = Event::parse(bytes).filter(|e| e.kind == 1 || e.kind == 0 && e.flags & Event::PRE_EXISTING == 0) else { return };
        self.number += 1;
        self.number_at = Some(now);
        self.numbers.insert(e.uid, self.number);
        let session = self.session;
        self.all.iter_mut().filter(|x| e.kind == 1 && x.session == session && x.uid == e.uid).for_each(|x| x.changing = true);
    }

    fn new_id(&mut self) -> u32 {
        self.last_id += 1;
        self.last_id
    }

    /// The notification with this id, if it still says what it said when the id was given.
    pub fn as_named(&self, id: u32) -> Option<&Entry> {
        self.live().find(|e| e.n.id == id && !e.changing)
    }

    pub fn arrive(&mut self, mut r: Record, now: Instant) {
        if !r.app_id.is_empty() {
            self.names.insert(r.app_id.clone(), r.app.clone());
            if let Some(n) = self.numbers.get(&r.uid) {
                // the phone doesn't answer in the order of the events
                let newest = self.newest.entry(r.app_id.clone()).or_default();
                *newest = (*newest).max(*n);
            }
        }
        // it was on its way when the app was forgotten
        let may = |w: &str| self.grants.get(&w.to_lowercase()).map_or(Depth::App, |g| g.depth);
        if r.depth > may(&r.app_id).max(may(&r.app)) {
            r = Record { uid: r.uid, flags: r.flags, category: r.category, modified: r.modified, quiet: r.quiet, app_id: r.app_id, app: r.app, ..Record::default() };
        }
        // a call that rings while we connect rings now
        let old = r.flags & Event::PRE_EXISTING != 0 && r.category != Event::INCOMING_CALL;
        let text = r.depth == Depth::Text;
        let same_text = |n: &Notification| n.app_id == r.app_id && n.title == r.title && n.subtitle == r.subtitle && n.message == r.message;
        let (mut changed, mut at) = (false, (!old).then_some(now));
        if let Some(i) = self.all.iter().position(|e| e.session == self.session && e.uid == r.uid && !e.gone) {
            let both = text && self.all[i].depth == Depth::Text;
            if !both || same_text(&self.all[i].n) {
                // without both texts nobody can tell whether it says anything new: no news, but a yes to it is over
                if !both && (r.modified || self.all[i].changing) {
                    self.all[i].n.id = self.new_id();
                }
                self.all[i].fill(r);
                return;
            }
            // changed on the phone: news, and another one for whoever said yes to the old text
            self.all.remove(i);
            changed = true;
        } else if r.quiet {
            return;
        } else if let Some(i) = self.all.iter().position(|e| text && e.session != self.session && e.n.date == iso(&r.date) && same_text(&e.n)) {
            // the phone sends what it still shows again after a reconnect
            at = self.all.remove(i).and_then(|e| e.at).or(at);
        }
        let old = old && !changed;
        let id = self.new_id();
        let seq = if old { 0 } else { self.last_seq + 1 };
        self.last_seq += !old as u64;
        let (uid, depth, flags, category) = (r.uid, r.depth, r.flags, r.category);
        let n = notification(id, r, old);
        let place = if old { self.all.iter().position(|e| e.n.pre_existing && e.n.date <= n.date).unwrap_or(self.all.len()) } else { 0 };
        self.all.insert(place, Entry { n, depth, uid, session: self.session, seq, at, flags, category, gone: false, unread: false, changing: false });
        self.all.truncate(KEEP);
    }

    /// One of this app (bundle id or name, in lower case) came after this number.
    pub fn came(&self, who: &str, since: u64) -> bool {
        let is = |id: &String| same(id, who) || self.names.get(id).is_some_and(|n| same(n, who));
        self.newest.iter().any(|(id, n)| *n > since && is(id))
    }

    pub fn remove(&mut self, uid: u32) {
        let session = self.session;
        self.numbers.remove(&uid);
        for e in self.all.iter_mut().filter(|e| e.session == session && e.uid == uid) {
            e.gone = true;
        }
    }

    pub fn unread(&mut self, uid: u32) {
        let session = self.session;
        for e in self.all.iter_mut().filter(|e| e.session == session && e.uid == uid) {
            e.unread = true;
        }
    }

    /// What the phone shows now, or showed last.
    pub fn live(&self) -> impl DoubleEndedIterator<Item = &Entry> {
        self.all.iter().filter(|e| e.session == self.session && !e.gone)
    }

    /// The bundle id of the one app that `app` names, by its id or name, in lower case. An app nobody has heard of yet
    /// is taken as written.
    pub fn resolve(&self, app: &str) -> Result<String> {
        let who = app.trim().to_lowercase();
        if who.is_empty() {
            return Err(Error::new(Code::BadRequest, "Name the app"));
        }
        let all = || self.names.iter();
        if all().any(|(id, _)| same(id, &who)) {
            return Ok(who);
        }
        let mut ids: Vec<&String> = all().filter(|(_, n)| same(n, &who)).map(|(id, _)| id).collect();
        ids.sort();
        match &ids[..] {
            [] => Ok(who),
            [one] => Ok(one.to_lowercase()),
            _ => Err(Error::new(Code::AmbiguousTarget, "Several apps have that name: give the bundle ID").closest(ids.into_iter().cloned().collect())),
        }
    }

    /// Lets this app be read, `most` long at least. None: for good. Returns what may be read now.
    pub fn grant(&mut self, who: &str, depth: Depth, most: Option<Duration>, now: Instant) -> Depth {
        if self.grants.get(who).is_some_and(|g| g.until.is_some_and(|u| u <= now)) {
            self.grants.remove(who);
        }
        let g = self.grants.entry(who.into()).or_insert(Grant { depth, until: Some(now) });
        g.depth = g.depth.max(depth);
        g.until = g.until.and_then(|u| Some(u.max(now + most?)));
        g.depth
    }

    /// Takes back what was allowed, and what was read of it.
    pub fn revoke(&mut self, who: &str) {
        self.grants.remove(who);
        let names = self.grants.keys().cloned().collect::<Vec<_>>();
        self.all.iter_mut().filter(|e| e.of(who) && !names.iter().any(|w| e.of(w))).for_each(Entry::forget);
        // nothing is left of one that is over
        let session = self.session;
        self.all.retain(|e| e.depth > Depth::App || e.session == session && !e.gone);
    }

    /// What this app may have been granted as: its bundle id, and its name.
    pub fn aliases(&self, who: &str) -> Vec<String> {
        let names = self.names.iter().filter(|(id, n)| same(id, who) || same(n, who)).flat_map(|(id, n)| [id.to_lowercase(), n.to_lowercase()]);
        let mut all: Vec<String> = names.chain([who.to_string()]).collect();
        all.sort();
        all.dedup();
        all
    }

    /// The apps whose time is over.
    pub fn expired(&self, now: Instant) -> Vec<String> {
        self.grants.iter().filter(|(_, g)| g.until.is_some_and(|u| u <= now)).map(|(w, _)| w.clone()).collect()
    }

    pub fn granted(&self) -> Vec<(String, Depth)> {
        self.grants.iter().map(|(w, g)| (w.clone(), g.depth)).collect()
    }

    /// The phone's id for an action, and its connection.
    pub fn actionable(&self, id: u32, positive: bool) -> Result<(u64, u32)> {
        let bad = |m: &str| Err(Error::new(Code::BadRequest, m));
        let Some(e) = self.all.iter().find(|e| e.n.id == id) else { return bad("There is no notification with this id, or it changed since. List them again, and ask again about what it says now.") };
        if e.changing {
            return bad("This notification has just changed. List them again, and ask again about what it says now.");
        }
        if e.gone {
            return bad("This notification is no longer on the phone.");
        }
        if e.session != self.session || !self.connected {
            return bad("This notification is from an earlier connection to the phone, so its id is no longer valid. List them again.");
        }
        match if positive { &e.n.positive } else { &e.n.negative } {
            Some(_) => Ok((e.session, e.uid)),
            None if e.depth == Depth::App => bad("What the buttons of this notification are called was not read: name its app first."),
            None => bad(if positive { "This notification has no positive action." } else { "This notification has no negative action." }),
        }
    }
}

fn notification(id: u32, r: Record, old: bool) -> Notification {
    // a button without a label gets none from us: what it does couldn't be told
    let label = |text: String| Some(text).filter(|t| !t.is_empty());
    Notification {
        id,
        app_id: r.app_id,
        app: r.app,
        title: r.title,
        subtitle: r.subtitle,
        message: r.message,
        date: iso(&r.date),
        category: category_name(r.category).into(),
        pre_existing: old,
        positive: label(r.positive),
        negative: label(r.negative),
    }
}

/// `20261227T140501` as `2026-12-27T14:05:01`, the phone's local time.
fn iso(d: &str) -> String {
    let b = d.as_bytes();
    if b.len() != 15 || b[8] != b'T' || !b.iter().enumerate().all(|(i, c)| i == 8 || c.is_ascii_digit()) {
        return d.into();
    }
    format!("{}-{}-{}T{}:{}:{}", &d[..4], &d[4..6], &d[6..8], &d[9..11], &d[11..13], &d[13..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(uid: u32, title: &str, flags: u8) -> Record {
        Record { uid, title: title.into(), flags, depth: Depth::Text, date: "20261227T140501".into(), app_id: "a".into(), app: "A".into(), ..Record::default() }
    }

    fn with(uid: u32, title: &str, flags: u8, positive: &str) -> Record {
        Record { positive: positive.into(), ..rec(uid, title, flags) }
    }

    fn bare(uid: u32, app: &str) -> Record {
        Record { uid, app_id: app.into(), app: app.to_uppercase(), ..Record::default() }
    }

    /// App `a` may be read.
    fn kept() -> Kept {
        let mut k = Kept::default();
        k.grant("a", Depth::Text, None, Instant::now());
        k.connect();
        k
    }

    impl Kept {
        fn got(&mut self, r: Record) {
            self.arrive(r, Instant::now());
        }

        fn news(&self) -> usize {
            self.all.iter().filter(|e| e.seq > 0).count()
        }

        fn titles(&self) -> Vec<&str> {
            self.live().map(|e| e.n.title.as_str()).collect()
        }
    }

    #[test]
    fn newest_first_and_only_the_last_200() {
        let mut k = kept();
        for i in 0..250 {
            k.got(rec(i, &format!("n{i}"), 0));
        }
        assert_eq!(k.all.len(), KEEP);
        assert_eq!(k.all[0].n.title, "n249");
        // one that was there before goes behind the newer ones
        k.got(Record { date: "20200101T000000".into(), ..rec(999, "old", Event::PRE_EXISTING) });
        assert_eq!(k.all[0].n.title, "n249");
        let mut k = kept();
        k.got(bare(1, "x"));
        k.got(rec(2, "old", Event::PRE_EXISTING));
        assert_eq!(k.titles(), ["", "old"], "a new one without a date stays in front");
    }

    #[test]
    fn ids_die_with_the_connection() {
        let mut k = kept();
        k.got(with(1, "first", 0, "Reply"));
        let id = k.all[0].n.id;
        assert_eq!(k.actionable(id, true).unwrap(), (1, 1));
        assert!(k.actionable(id, false).unwrap_err().detail.contains("no negative"));
        // the phone uses uid 1 again for another one, and sends "first" again under uid 2
        k.connected = false;
        assert!(k.actionable(id, true).unwrap_err().detail.contains("earlier connection"));
        k.connect();
        k.got(rec(1, "other", 0));
        assert!(k.actionable(id, true).unwrap_err().detail.contains("earlier connection"));
        k.got(with(2, "first", Event::PRE_EXISTING, "Reply"));
        let mut t = k.titles();
        t.sort();
        assert_eq!(t, ["first", "other"], "shown once");
        assert!(k.actionable(id, true).unwrap_err().detail.contains("no notification with this id"));
        let new = k.all.iter().find(|e| e.n.title == "first").unwrap();
        assert!(new.at.is_some(), "it is known when it came");
        let new = new.n.id;
        assert_eq!(k.actionable(new, true).unwrap(), (2, 2));
        k.remove(2);
        assert!(k.actionable(new, true).unwrap_err().detail.contains("no longer on the phone"));
        assert_eq!(k.titles(), ["other"], "one that is gone is not listed");
    }

    #[test]
    fn a_change_is_news_once() {
        let mut k = kept();
        k.got(rec(1, "a", Event::PRE_EXISTING));
        assert!(k.news() == 0);
        k.got(rec(1, "a", 0));
        assert!(k.news() == 0, "the same text");
        k.got(rec(1, "b", 0));
        assert_eq!((k.news(), k.titles()), (1, vec!["b"]));
        k.got(Record { category: Event::INCOMING_CALL, ..rec(5, "Caller", Event::PRE_EXISTING) });
        assert!(!k.all[0].n.pre_existing, "it rings now");
        assert_eq!(k.all[0].n.category, INCOMING_CALL);
    }

    /// The phone says that one was added (0), changed (1) or removed (2).
    fn event(k: &mut Kept, kind: u8, flags: u8, uid: u8) {
        k.event(&[kind, flags, 4, 1, uid, 0, 0, 0], Instant::now());
    }

    #[test]
    fn a_yes_ends_when_the_text_changes() {
        let mut k = kept();
        let one = |k: &Kept| k.live().next().unwrap().n.id;
        let changed = |uid, title: &str| Record { modified: true, ..with(uid, title, 0, "Pay") };
        k.got(with(1, "Pay Ann 5?", 0, "Pay"));
        let id = one(&k);
        k.got(changed(1, "Pay Ann 5?"));
        assert!(k.actionable(id, true).is_ok(), "nothing new in it");
        // from the first word of a change on, and for good
        event(&mut k, 1, 0, 1);
        assert!(k.as_named(id).is_none() && k.actionable(id, true).unwrap_err().detail.contains("just changed"));
        k.got(changed(1, "Pay Bob 900?"));
        assert!(k.actionable(id, true).is_err() && k.actionable(one(&k), true).is_ok());
        // read again before the phone's own round comes to it
        let id = one(&k);
        event(&mut k, 1, 0, 1);
        k.got(Record { quiet: true, modified: false, ..changed(1, "Pay Cy 7?") });
        assert!(k.actionable(id, true).is_err());
        // only its button is known, so nobody can tell what changed
        let mut k = Kept::default();
        k.grant("a", Depth::Labels, None, Instant::now());
        k.connect();
        let labels = |modified| Record { depth: Depth::Labels, title: String::new(), modified, ..with(1, "", 0, "Pay") };
        k.got(labels(false));
        let id = one(&k);
        k.got(Record { quiet: true, ..labels(false) });
        assert!(k.as_named(id).is_some(), "read once more");
        k.got(labels(true));
        assert!(k.as_named(id).is_none() && k.live().count() == 1);
    }

    #[test]
    fn the_newest_of_an_app_is_known_when_it_is_forgotten() {
        let mut k = kept();
        for uid in 1..=2 {
            event(&mut k, 0, 0, uid);
        }
        k.got(bare(1, "x"));
        k.got(bare(2, "y"));
        event(&mut k, 2, 0, 1);
        k.remove(1);
        k.connected = false;
        k.connect();
        assert!(k.all.is_empty());
        assert!(k.came("x", 0) && !k.came("x", 1) && k.came("y", 1));
        // sent again under other ids, a call among them: none is new
        for uid in 1..=2 {
            event(&mut k, 0, Event::PRE_EXISTING, uid);
        }
        k.got(Record { flags: Event::PRE_EXISTING, ..bare(1, "y") });
        k.got(Record { flags: Event::PRE_EXISTING, category: Event::INCOMING_CALL, ..bare(2, "phone") });
        assert_eq!(k.number, 2);
        assert!(!k.came("y", 2) && !k.came("phone", 0) && k.live().any(|e| e.call() && e.at.is_some()), "it rings all the same");
    }

    #[test]
    fn events_count_before_their_app_is_known() {
        let mut k = kept();
        for uid in 1..=3 {
            event(&mut k, 0, 0, uid);
        }
        assert_eq!(k.number, 3);
        // the answers come the other way round, and one never
        k.got(bare(3, "x"));
        k.got(bare(1, "x"));
        assert!(k.came("x", 2) && !k.came("x", 3));
        // a change counts whatever it changed, also of one that was there before
        event(&mut k, 1, 0, 1);
        event(&mut k, 1, Event::PRE_EXISTING, 9);
        assert_eq!(k.number, 5);
        k.got(bare(1, "x"));
        assert!(k.came("x", 3) && !k.came("x", 4));
        k.event(&[0, 0, 4], Instant::now());
        event(&mut k, 7, 0, 5);
        assert_eq!(k.number, 5, "no event");
    }

    #[test]
    fn reading_one_that_is_there_is_no_news() {
        let mut k = kept();
        k.got(bare(1, "a"));
        let (id, seq) = (k.all[0].n.id, k.last_seq);
        assert_eq!(seq, 1);
        k.got(Record { quiet: true, ..rec(1, "text", 0) });
        assert_eq!((k.titles(), k.all[0].n.id, k.last_seq), (vec!["text"], id, seq));
        k.got(Record { quiet: true, ..rec(9, "removed meanwhile", 0) });
        assert_eq!(k.all.len(), 1);
    }

    #[test]
    fn an_app_is_read_until_its_time_is_over() {
        let mut k = Kept::default();
        k.connect();
        let t = Instant::now();
        let min = Duration::from_secs(60);
        assert_eq!(k.grant("a", Depth::Text, Some(min), t), Depth::Text);
        assert_eq!(k.grant("a", Depth::Labels, Some(min * 2), t), Depth::Text, "never less while it lasts");
        k.grant("b", Depth::Text, None, t);
        k.got(rec(1, "live", 0));
        k.got(rec(2, "gone", 0));
        k.remove(2);
        assert!(k.expired(t + min).is_empty());
        k.grant("c", Depth::Text, Some(min), t);
        assert_eq!(k.grant("c", Depth::Labels, Some(min), t + min), Depth::Labels, "one that is over counts no more");
        k.revoke("c");
        assert_eq!(k.expired(t + min * 2), ["a"]);
        k.revoke("a");
        assert_eq!(k.titles(), [""], "that it is there is still known");
        assert_eq!(k.all.len(), 1, "nothing is left of the one that is gone");
        assert!(k.all[0].n.date.is_empty() && k.all[0].n.positive.is_none());
        k.got(rec(3, "was on its way", 0));
        assert_eq!(k.titles(), ["", ""]);
        assert_eq!(k.granted(), [("b".to_string(), Depth::Text)]);
    }

    #[test]
    fn a_grant_by_id_outlives_one_by_name() {
        let mut k = kept();
        let t = Instant::now();
        k.grant("com.x", Depth::Text, None, t);
        k.grant("x", Depth::Text, Some(Duration::ZERO), t);
        k.got(Record { app_id: "com.x".into(), app: "X".into(), ..rec(1, "text", 0) });
        k.revoke("x");
        assert_eq!(k.titles(), ["text"]);
    }

    #[test]
    fn one_app_or_an_error() {
        let mut k = kept();
        for (id, n) in [("com.a", "Mail"), ("com.b", "Mail"), ("com.c", "Chat")] {
            k.names.insert(id.into(), n.into());
        }
        assert_eq!(k.resolve(" CHAT ").unwrap(), "com.c");
        assert_eq!(k.resolve("Com.A").unwrap(), "com.a");
        assert_eq!(k.resolve("com.new").unwrap(), "com.new");
        let e = k.resolve("mail").unwrap_err();
        assert_eq!((e.code, e.closest), (Code::AmbiguousTarget, vec!["com.a".to_string(), "com.b".into()]));
        assert_eq!(k.resolve(" ").unwrap_err().code, Code::BadRequest);
    }

    #[test]
    fn a_button_without_a_label_is_none() {
        let mut k = kept();
        k.got(rec(1, "t", Event::POSITIVE | Event::NEGATIVE));
        assert!(k.all[0].n.positive.is_none() && k.all[0].n.negative.is_none());
        k.got(bare(2, "x"));
        let id = k.all[0].n.id;
        assert!(k.actionable(id, true).unwrap_err().detail.contains("name its app"));
    }

    #[test]
    fn dates() {
        assert_eq!(iso("20261227T140501"), "2026-12-27T14:05:01");
        for odd in ["", "soon", "20261227 140501", "2026122é140501"] {
            assert_eq!(iso(odd), odd);
        }
    }
}
