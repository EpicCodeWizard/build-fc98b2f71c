//! The one owner of the connection for the phone's notifications and its player: connects,
//! subscribes, reconnects, and carries commands to both.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{mpsc as std_mpsc, Arc};
use std::time::{Duration, Instant};

use phone::{PlayOutcome, Playing};
use proto::{Code, Error, Tri};
use tokio::sync::mpsc;

use super::radio::{Ev, Events, Link, Radio, Service, Write};
use super::kept::Kept;
use super::{InboxEvent, Shared, Times};
use crate::ams::player::{self, Player, Put, Wish};
use crate::ams::wire;
use crate::ancs::engine::{Engine, Out, Step};
use crate::ancs::error::{AppError, AppResult};
use crate::ancs::gatt::is_timed_out;
use crate::ancs::wire::Depth;

/// After this many refusals the user isn't just looking for the switch.
const PATIENCE: u32 = 30;

pub(super) type Acted = std::result::Result<(), String>;

pub(super) enum Cmd {
    /// `id`: what the user said yes to. Not sent if it changed since.
    Act { session: u64, id: u32, uid: u32, positive: bool, done: std_mpsc::Sender<Acted> },
    Know(Vec<(String, String)>),
    /// Read this much of the notifications of an app (bundle id or name, in lower case), those that are there and those to
    /// come. Answers whether it was asked for.
    Want { who: String, depth: Depth, done: std_mpsc::Sender<bool> },
    /// Ask for no more of these. The sender is dropped once that is so.
    Revoke(Vec<String>, std_mpsc::Sender<()>),
    /// The flag: nobody wants it any more.
    Wish(Wish, Arc<AtomicBool>, std_mpsc::Sender<proto::Result<PlayOutcome>>),
    Look(std_mpsc::Sender<proto::Result<Playing>>),
    Retry,
    Stop,
}

/// Why an attempt or a connection ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum End {
    Stop,
    /// Asked to try again at once.
    Again,
    /// The link went away, or was never there.
    Dropped,
    /// No answer: iOS holds requests while its own prompt is up, and the first one after a start
    /// is often cancelled.
    NoAnswer,
    SharingOff,
    NoBond,
    Failed,
}

pub(super) fn classify(e: &AppError) -> End {
    let s = e.to_string();
    let d = s.to_ascii_lowercase();
    if crate::nobond::in_detail(&s) {
        End::NoBond
    } else if is_timed_out(&s) || d.contains("0x800704c7") || d.contains("cancel") {
        End::NoAnswer
    } else if ["0x80650008", "att 0x08", "insufficient authorization", "access denied", "0x80070005"].iter().any(|x| d.contains(x)) {
        End::SharingOff
    } else if d.contains("unreachable") || d.contains("0x8007048f") {
        End::Dropped
    } else {
        End::Failed
    }
}

/// How long to wait after the `n`th attempt in a row that failed (from 1). The first retry after
/// no answer or a drop goes at once. iOS says nothing when the user turns sharing on, so a
/// refusal is asked again: every 2 s for the first minute, then every 15 s.
pub(super) fn backoff(n: u32, end: End) -> Duration {
    if n <= 1 && matches!(end, End::NoAnswer | End::Dropped) {
        return Duration::ZERO;
    }
    if end == End::SharingOff && n > PATIENCE {
        return Duration::from_secs(15);
    }
    let cap = if matches!(end, End::Failed | End::SharingOff) { 2000 } else { 1000 };
    Duration::from_millis((250u64 << n.saturating_sub(1).min(4)).min(cap))
}

pub(super) struct Driver<R> {
    pub radio: R,
    pub shared: Arc<Shared>,
    pub cmds: mpsc::UnboundedReceiver<Cmd>,
    pub events: Box<dyn Fn(InboxEvent) + Send + Sync>,
    pub media: bool,
    pub times: Times,
    /// The last lasting trouble that was told.
    pub told: Option<InboxEvent>,
}

/// What goes on over one connection.
struct Talk<L: Link> {
    link: L,
    ev: L::Events,
    /// What the phone said and nobody looked at yet, except to count it.
    said: VecDeque<Ev>,
    /// None: the phone doesn't share its notifications.
    ancs: Option<Engine>,
    player: Option<Player>,
    acts: HashMap<u64, std_mpsc::Sender<Acted>>,
    wishes: HashMap<u64, (Arc<AtomicBool>, std_mpsc::Sender<proto::Result<PlayOutcome>>)>,
    looks: HashMap<u64, std_mpsc::Sender<proto::Result<Playing>>>,
    ticket: u64,
    /// When the command in flight is given up, and the engine's count when that was set.
    answer: Option<(Instant, u64)>,
    refusals: u32,
    ask_again: Instant,
    /// The phone tells what it shows right after the subscription, and not when that is all.
    settles: Option<Instant>,
}

fn away() -> Error {
    Error::new(Code::DeviceError, "The phone's Bluetooth is not connected now, so nothing was sent")
}

fn no_player() -> Error {
    Error { retryable: false, ..Error::new(Code::DeviceError, "The phone doesn't offer its player over Bluetooth now, so nothing was sent") }
}

impl<R: Radio> Driver<R> {
    pub async fn run(mut self) {
        let mut tries = 0;
        loop {
            let session = self.shared.kept().session;
            let end = match self.connect().await {
                Ok(end) => end,
                Err(e) => {
                    // error texts name statuses and never carry content
                    tracing::info!("notifications: {e}");
                    if crate::stale::ancs_failure_counts(&e.to_string()) {
                        (self.events)(InboxEvent::Failed);
                    }
                    classify(&e)
                }
            };
            let was_up = {
                let mut k = self.shared.kept();
                let up = std::mem::take(&mut k.connected);
                match end {
                    End::SharingOff => k.sharing = Tri::Off,
                    End::NoBond => k.sharing = Tri::Unknown,
                    _ => {}
                }
                up || k.session != session
            };
            // whoever waits looks again
            self.shared.news.notify_all();
            if was_up {
                (self.events)(InboxEvent::Lost);
                (tries, self.told) = (0, None);
            }
            match end {
                End::Stop => return,
                End::Again => {
                    tries = 0;
                    continue;
                }
                End::SharingOff => self.tell(InboxEvent::SharingOff),
                End::NoBond => self.tell(InboxEvent::NoBond),
                _ => {}
            }
            tries += 1;
            // far enough for "never"
            let wait = if end == End::NoBond { Duration::from_secs(30 * 24 * 3600) } else { backoff(tries, end) };
            if !self.idle(Instant::now() + wait).await {
                return;
            }
        }
    }

    /// Once, until something else happened.
    fn tell(&mut self, e: InboxEvent) {
        if self.told.replace(e) != Some(e) {
            (self.events)(e);
        }
    }

    /// Waits, answering commands meanwhile. Ends early on `retry`. False: stop.
    async fn idle(&mut self, end: Instant) -> bool {
        while Instant::now() < end {
            let soon = end.min(Instant::now() + self.times.sweep);
            tokio::select! {
                _ = tokio::time::sleep_until(soon.into()) => drop(self.shared.sweep()),
                c = self.cmds.recv() => match unconnected(&self.shared, c) {
                    Some(End::Stop) => return false,
                    Some(_) => return true,
                    None => {}
                },
            }
        }
        true
    }

    async fn connect(&mut self) -> AppResult<End> {
        let (link, mut ev) = {
            let open = self.radio.open();
            tokio::pin!(open);
            loop {
                tokio::select! {
                    biased;
                    r = &mut open => break r?,
                    c = self.cmds.recv() => if let Some(end) = unconnected(&self.shared, c) { return Ok(end) },
                    _ = tokio::time::sleep(self.times.sweep) => drop(self.shared.sweep()),
                }
            }
        };
        // the first notifications can come before both subscriptions are through
        let mut early = VecDeque::new();
        let subscribed = {
            let sub = link.subscribe(Service::Notifications);
            tokio::pin!(sub);
            loop {
                tokio::select! {
                    biased;
                    r = &mut sub => break r,
                    e = ev.next() => match e {
                        Ev::Down => return Ok(End::Dropped),
                        e => early.push_back(e),
                    },
                    // `retry`: one is under way
                    c = self.cmds.recv() => if unconnected(&self.shared, c) == Some(End::Stop) { return Ok(End::Stop) },
                }
            }
        };
        let now = Instant::now();
        let mut t = Talk {
            link,
            ev,
            said: early,
            ancs: None,
            player: None,
            acts: HashMap::new(),
            wishes: HashMap::new(),
            looks: HashMap::new(),
            ticket: 0,
            answer: None,
            refusals: 0,
            ask_again: now,
            settles: None,
        };
        let refused = match subscribed {
            Ok(()) => {
                self.subscribed(&mut t);
                None
            }
            // the player may be there all the same
            Err(e) if self.media && classify(&e) == End::SharingOff => Some(e),
            Err(e) => return Err(e),
        };
        if self.media {
            self.find_player(&mut t).await;
        }
        if let Some(e) = refused {
            if t.player.is_none() {
                return Err(e);
            }
            self.shut_out(&mut t);
        }
        let r = self.stream(&mut t).await;
        // nothing is sent again on the next connection
        self.lose_player(&mut t);
        r
    }

    fn subscribed<L: Link>(&mut self, t: &mut Talk<L>) {
        let mut k = self.shared.kept();
        k.connect();
        t.said.iter().for_each(|e| count(&mut k, e));
        t.ancs = Some(Engine::new(k.names.clone(), k.granted()));
        drop(k);
        t.settles = Some(Instant::now() + self.times.quiet);
        self.told = None;
        (self.events)(InboxEvent::Subscribed);
    }

    /// The phone refuses its notifications while the connection goes on for the player.
    fn shut_out<L: Link>(&mut self, t: &mut Talk<L>) {
        self.shared.kept().sharing = Tri::Off;
        t.refusals += 1;
        t.ask_again = Instant::now() + backoff(t.refusals, End::SharingOff);
        self.tell(InboxEvent::SharingOff);
    }

    async fn find_player(&mut self, t: &mut Talk<R::Link>) {
        self.lose_player(t);
        match t.link.subscribe(Service::Media).await {
            Ok(()) => {
                let p = Player::default();
                let write = p.start();
                t.player = Some(p);
                self.carry_media(t, player::Step { write, ..player::Step::default() }).await;
            }
            Err(e) => tracing::info!("player: {e}"),
        }
    }

    fn lose_player(&mut self, t: &mut Talk<R::Link>) {
        if let Some(p) = t.player.take() {
            let s = p.lost();
            t.reply(s);
        }
        t.wishes.clear();
        t.looks.clear();
    }

    async fn stream(&mut self, t: &mut Talk<R::Link>) -> AppResult<End> {
        loop {
            let wake = t.wake().unwrap_or(Instant::now() + self.times.sweep).min(Instant::now() + self.times.sweep);
            let e = match t.said.pop_front() {
                Some(e) => Some(e),
                None => tokio::select! {
                    // what the phone says first: a wish is judged by its latest word
                    biased;
                    e = t.ev.next() => {
                        count(&mut self.shared.kept(), &e);
                        Some(e)
                    }
                    c = self.cmds.recv() => {
                        if let Some(end) = self.command(t, c).await? {
                            return Ok(end);
                        }
                        None
                    }
                    _ = tokio::time::sleep_until(wake.into()) => None,
                },
            };
            match e {
                None => {}
                Some(Ev::Down) => return Ok(End::Dropped),
                // the handles may be stale: a fresh subscription
                Some(Ev::Changed) if !self.media => return Ok(End::Dropped),
                Some(Ev::Changed) => {
                    if t.ancs.is_some() && !t.link.same(Service::Notifications).await {
                        return Ok(End::Dropped);
                    }
                    t.ask_again = Instant::now();
                    if t.player.is_none() || !t.link.same(Service::Media).await {
                        self.find_player(t).await;
                    }
                }
                Some(Ev::Source(b)) => {
                    t.settles = t.settles.map(|_| Instant::now() + self.times.quiet);
                    let s = t.ancs.as_mut().map(|a| a.source(&b)).unwrap_or_default();
                    self.carry(t, s).await?;
                }
                Some(Ev::Data(b)) => {
                    let s = t.ancs.as_mut().map(|a| a.data(&b)).unwrap_or_default();
                    self.carry(t, s).await?;
                }
                Some(Ev::Media(b)) => {
                    let s = t.player.as_mut().map(|p| p.update(&b, Instant::now())).unwrap_or_default();
                    self.carry_media(t, s).await;
                }
                Some(Ev::Commands(b)) => {
                    if let Some(p) = &mut t.player {
                        p.supported(&b);
                    }
                }
            }
            self.time(t).await?;
        }
    }

    /// What is due by now.
    async fn time(&mut self, t: &mut Talk<R::Link>) -> AppResult<()> {
        let now = Instant::now();
        for who in self.shared.sweep() {
            if let Some(a) = &mut t.ancs {
                a.want(&who, Depth::App);
            }
        }
        if let (Some(a), Some((end, _))) = (&mut t.ancs, t.answer) {
            if end <= now {
                t.answer = None;
                let s = a.failed("no answer in time");
                self.carry(t, s).await?;
            }
        }
        if t.settles.is_some_and(|s| s <= now) {
            t.settles = None;
            self.carry(t, Step::default()).await?;
        }
        if let Some(p) = t.player.as_mut().filter(|p| p.deadline().is_some_and(|d| d <= now)) {
            let s = p.tick(now);
            self.carry_media(t, s).await;
        }
        if t.ancs.is_none() && t.ask_again <= now {
            match t.link.subscribe(Service::Notifications).await {
                Ok(()) => self.subscribed(t),
                Err(e) if classify(&e) == End::SharingOff => self.shut_out(t),
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Some: the connection ends.
    async fn command(&mut self, t: &mut Talk<R::Link>, c: Option<Cmd>) -> AppResult<Option<End>> {
        match c {
            None | Some(Cmd::Stop) => return Ok(Some(End::Stop)),
            Some(Cmd::Retry) => (t.refusals, t.ask_again) = (0, Instant::now()),
            Some(Cmd::Know(n)) => {
                for (id, name) in n {
                    if let Some(a) = &mut t.ancs {
                        a.know(id.clone(), name.clone());
                    }
                    self.shared.kept().names.insert(id, name);
                }
            }
            Some(Cmd::Act { session, id, uid, positive, done }) => {
                let Some(a) = t.ancs.as_mut().filter(|_| session == self.shared.kept().session) else {
                    let _ = done.send(Err("the phone reconnected, list the notifications again".into()));
                    return Ok(None);
                };
                if self.shared.kept().as_named(id).is_none() {
                    let _ = done.send(Err("it changed or is gone, list the notifications again".into()));
                    return Ok(None);
                }
                t.ticket += 1;
                t.acts.insert(t.ticket, done);
                let s = a.act(uid, positive, t.ticket);
                self.carry(t, s).await?;
            }
            Some(Cmd::Want { who, depth, done }) => {
                let less: Vec<_> = {
                    let mut k = self.shared.kept();
                    let session = k.session;
                    let less = k.all.iter_mut().filter(|e| e.session == session && !e.gone && (e.depth < depth || e.changing) && e.of(&who));
                    less.map(|e| {
                        e.unread = false;
                        e.record()
                    })
                    .collect()
                };
                let mut steps = Vec::new();
                if let Some(a) = &mut t.ancs {
                    a.want(&who, depth);
                    // the newest is asked for last, and so goes first
                    steps.extend(less.into_iter().rev().map(|r| a.more(r, depth)));
                }
                let _ = done.send(t.ancs.is_some());
                for s in steps {
                    self.carry(t, s).await?;
                }
            }
            Some(Cmd::Revoke(who, _done)) => {
                if let Some(a) = &mut t.ancs {
                    who.iter().for_each(|w| a.want(w, Depth::App));
                }
            }
            Some(Cmd::Wish(w, stop, done)) => {
                let Some(p) = &mut t.player else {
                    let _ = done.send(Err(no_player()));
                    return Ok(None);
                };
                t.ticket += 1;
                let s = p.wish(t.ticket, w, Instant::now());
                t.wishes.insert(t.ticket, (stop, done));
                self.carry_media(t, s).await;
            }
            Some(Cmd::Look(done)) => {
                let Some(p) = &mut t.player else {
                    let _ = done.send(Err(no_player()));
                    return Ok(None);
                };
                t.ticket += 1;
                t.looks.insert(t.ticket, done);
                let s = p.look(t.ticket, Instant::now());
                self.carry_media(t, s).await;
            }
        }
        Ok(None)
    }

    /// Delivers what came out and writes the next command, until one waits for its answer.
    async fn carry(&mut self, t: &mut Talk<R::Link>, mut step: Step) -> AppResult<()> {
        loop {
            // on the air first, then the bookkeeping
            let Talk { link, ev, said, acts, ancs, .. } = &mut *t;
            let write = step.write.take().map(|c| link.write(Write::ControlPoint(c)));
            let out = std::mem::take(&mut step.out);
            if !out.is_empty() {
                self.deliver(out, acts);
            }
            let Some(write) = write else { break };
            let r = hearing(write, ev, said, &self.shared).await;
            let Some(a) = ancs else { break };
            step = match r {
                Ok(()) => a.written(),
                Err(e) => match classify(&e) {
                    // the phone's own refusals, 0xA0 to 0xA3
                    End::Failed | End::NoAnswer => a.failed(&e.to_string()),
                    _ => return Err(e),
                },
            };
        }
        if let Some(a) = &t.ancs {
            // counted from the last sign of life, so a long answer in many parts is not cut off
            let beats = a.beats();
            if !a.awaits_answer() {
                t.answer = None;
            } else if t.answer.is_none_or(|x| x.1 != beats) {
                t.answer = Some((Instant::now() + self.times.answer, beats));
            }
            let settling = !a.idle() || t.settles.is_some();
            let mut k = self.shared.kept();
            k.telling &= settling;
            if std::mem::replace(&mut k.settling, settling) != settling {
                drop(k);
                self.shared.news.notify_all();
            }
        }
        Ok(())
    }

    fn deliver(&self, out: Vec<Out>, acts: &mut HashMap<u64, std_mpsc::Sender<Acted>>) {
        let mut k = self.shared.kept();
        for o in out {
            match o {
                Out::Arrived(r) => k.arrive(r, Instant::now()),
                Out::Removed(uid) => k.remove(uid),
                Out::Unread(uid) => k.unread(uid),
                Out::Named(id, name) => drop(k.names.insert(id, name)),
                Out::Acted(n, r) => {
                    if let Some(done) = acts.remove(&n) {
                        let _ = done.send(r);
                    }
                }
            }
        }
        drop(k);
        self.shared.news.notify_all();
    }

    async fn carry_media(&mut self, t: &mut Talk<R::Link>, mut step: player::Step) {
        loop {
            let (mut next, mut more) = (player::Step::default(), false);
            for w in std::mem::take(&mut step.write) {
                let command = matches!(w, Put::Command(_));
                if command && t.wishes.values().any(|w| w.0.load(Relaxed)) {
                    next = t.player.as_mut().map(Player::stop).unwrap_or_default();
                    continue;
                }
                let main = w == Put::Watch(wire::WATCH_PLAYER);
                let Talk { link, ev, said, .. } = &mut *t;
                let r = link.write(match w {
                    Put::Command(c) => Write::Command(c as u8),
                    Put::Watch(b) => Write::Watch(b),
                });
                let Err(e) = hearing(r, ev, said, &self.shared).await else { continue };
                tracing::info!("player: {e}");
                if main {
                    return self.lose_player(t);
                }
                // without an answer it may have been done all the same: then what the player says decides
                if command && matches!(classify(&e), End::Failed | End::SharingOff | End::NoBond) {
                    next = t.player.as_mut().map(|p| p.refused(&e.to_string())).unwrap_or_default();
                }
            }
            if let Some((e, a)) = step.whole.take() {
                let b = t.link.whole(e, a).await.ok();
                next = t.player.as_mut().map(|p| p.whole(e, a, b.as_deref(), Instant::now())).unwrap_or_default();
            }
            t.reply(step);
            more |= !next.write.is_empty() || next.whole.is_some() || next.ended.is_some() || !next.looks.is_empty();
            if !more {
                return;
            }
            step = next;
        }
    }
}

impl<L: Link> Talk<L> {
    fn wake(&self) -> Option<Instant> {
        let ask = self.ancs.is_none().then_some(self.ask_again);
        self.answer.map(|a| a.0).into_iter().chain(self.settles).chain(self.player.as_ref().and_then(Player::deadline)).chain(ask).min()
    }

    fn reply(&mut self, s: player::Step) {
        if let Some((n, r)) = s.ended {
            if let Some((_, done)) = self.wishes.remove(&n) {
                let _ = done.send(r);
            }
        }
        for (n, p) in s.looks {
            if let Some(done) = self.looks.remove(&n) {
                let _ = done.send(Ok(p));
            }
        }
    }
}

/// Counts one that came, at the moment the phone says so.
fn count(k: &mut Kept, e: &Ev) {
    if let Ev::Source(b) = e {
        k.event(b, Instant::now());
    }
}

/// Waits for the answer to a write, and meanwhile counts what comes. It is looked at afterwards.
async fn hearing<T>(write: impl Future<Output = T>, ev: &mut impl Events, said: &mut VecDeque<Ev>, shared: &Shared) -> T {
    tokio::pin!(write);
    let mut down = false;
    loop {
        tokio::select! {
            biased;
            e = ev.next(), if !down => {
                count(&mut shared.kept(), &e);
                down = matches!(e, Ev::Down);
                said.push_back(e);
            }
            r = &mut write => return r,
        }
    }
}

/// A command while there is no connection. Nothing is kept for later. Some: what the driver does now.
fn unconnected(shared: &Shared, c: Option<Cmd>) -> Option<End> {
    match c {
        None | Some(Cmd::Stop) => return Some(End::Stop),
        Some(Cmd::Retry) => return Some(End::Again),
        Some(Cmd::Know(n)) => shared.kept().names.extend(n),
        Some(Cmd::Act { done, .. }) => drop(done.send(Err("the phone is not connected".into()))),
        Some(Cmd::Want { done, .. }) => drop(done.send(false)),
        Some(Cmd::Wish(_, _, done)) => drop(done.send(Err(away()))),
        Some(Cmd::Look(done)) => drop(done.send(Err(away()))),
        // the grant itself is gone already
        Some(Cmd::Revoke(..)) => {}
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_and_retries() {
        let bt = |s: &str| classify(&AppError::Bluetooth(s.into()));
        assert_eq!(bt("security error: insufficient encryption enabling notifications, ATT 0x0F (no bond on the phone)"), End::NoBond);
        assert_eq!(bt("ATT access denied enabling notifications (security error)"), End::SharingOff);
        assert_eq!(bt("security error: x (0x80650008)"), End::SharingOff);
        assert_eq!(bt("Control Point write failed: phone unreachable"), End::Dropped);
        assert_eq!(bt("ANCS characteristics timed out after 8 s: the phone did not answer"), End::NoAnswer);
        assert_eq!(bt("The operation was canceled by the user. (0x800704C7)"), End::NoAnswer);
        assert_eq!(bt("Control Point write protocol error 0xA2 (invalid_parameter(0xA2))"), End::Failed);
        assert_eq!(backoff(1, End::NoAnswer), Duration::ZERO);
        assert_eq!(backoff(1, End::SharingOff), Duration::from_millis(250));
        assert_eq!(backoff(PATIENCE, End::SharingOff), Duration::from_secs(2));
        assert_eq!(backoff(99, End::SharingOff), Duration::from_secs(15));
        assert_eq!(backoff(99, End::Dropped), Duration::from_secs(1));
    }
}
