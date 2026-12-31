//! The questions that only the user answers, see [`proto::approve`]. One is about one press on one screen: it can be answered
//! once, a yes is used up by that press, and all else is a no: silence, a crash of whoever shows it, a screen that changed.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pipe::{Client, News, Watch};
use proto::approve::{Act, Place, Question, Settled};
use proto::wire::Asks;
use proto::*;

use crate::here::{Here, Ours};
use crate::task::Task;
use crate::{Ask, Core, lock};

/// How long the user has. Long enough to come to the PC and open a terminal, and for clients that bring an answer after four
/// minutes; short enough that they still know what it was.
const TIME: Duration = Duration::from_secs(240);
/// A yes that no call has used by then is void.
const FRESH: Duration = Duration::from_secs(90);
/// After a no the same thing isn't asked again for so long: an agent that keeps asking gets a yes in the end.
const REST: Duration = Duration::from_secs(30);
/// Questions open at a time. More than that nobody reads.
const MOST: usize = 4;
/// Nobody reads a question and says yes in less.
const HUMAN: Duration = Duration::from_millis(600);
const NAME: usize = 120;
pub(crate) const TEXT: usize = 1500;
const HOW: &str = "Run `iphone-mcp approve` in a terminal that you opened yourself";

/// What is about to happen. Two of the same `what`, `to`, `text` and `app` are the same thing.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Deed {
    pub act: Act,
    pub what: String,
    pub to: Option<String>,
    pub text: Option<String>,
    pub app: Option<String>,
    /// The agent's words.
    pub reason: Option<String>,
    /// What is deleted or allowed, as the screen names it.
    pub thing: Option<Thing>,
    /// What tells whether a yes for a task covers it. None: it isn't about the screen.
    pub near: Option<Near>,
    /// `what` is a task, and all of it is shown.
    pub whole: bool,
    /// When the picture came that it was read from.
    pub at: Option<Instant>,
    /// Every line of the page that the question quotes, buttons included, also where `text` is cut. Only the status bar is left out.
    pub all: Option<String>,
    /// For what is sent: how many inputs the phone had got by then. A photo or a chat can change without a word on the page telling.
    pub inputs: Option<u64>,
    /// The page, where the yes is good for more than the next press.
    pub here: Option<Here>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Thing {
    /// All the words of a row.
    Row(String),
    /// What a box asks. The thing is named somewhere in it.
    Asked(String),
}

/// The screen a press is on.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Near {
    /// The app in front, by its name and its ID as far as they are known.
    pub apps: Vec<String>,
    pub page: String,
    /// All of the text that goes out. None: some of it can't be seen or told, and then no yes for a task covers it.
    pub out: Option<String>,
}

impl Deed {
    pub fn new(act: Act, what: impl Into<String>) -> Deed {
        Deed { act, what: what.into(), to: None, text: None, app: None, reason: None, thing: None, near: None, whole: false, at: None, all: None, inputs: None, here: None }
    }

    /// On the page that was asked about, if the yes is bound to one.
    fn is_here(&self, o: &Deed) -> bool {
        match (&self.here, &o.here) {
            (Some(now), Some(was)) => { let _ = was.is_still(now, &Ours::default()); true },
            (None, None) => true,
            _ => false,
        }
    }

    /// The reader can take one blank more or less, but no other letter. In what is sent a blank counts: "a part" and "apart".
    fn same(&self, o: &Deed) -> bool {
        let f = |s: &Option<String>| s.as_deref().map(squash).filter(|s| !s.is_empty());
        let line = |s: &Option<String>| s.as_deref().map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "));
        let blanks = self.act != Act::Send || line(&self.text) == line(&o.text);
        blanks && self.is_here(o) && self.act == o.act && squash(&self.what) == squash(&o.what) && f(&self.to) == f(&o.to) && f(&self.text) == f(&o.text) && f(&self.app) == f(&o.app)
    }

    /// The same a moment later, and what a yes to `o` covers: also the part of the page that the question didn't have room for.
    pub(crate) fn follows(&self, o: &Deed) -> bool {
        self.inputs == o.inputs && self.same_page(o) && (self.same(o) || self.ticks(&self.text, &o.text, o) && Deed { text: None, ..self.clone() }.same(&Deed { text: None, ..o.clone() }))
    }

    /// Line by line and in this order. Not the letters alone: "a part" and "apart" are two things here as well.
    fn same_page(&self, o: &Deed) -> bool {
        self.all == o.all || self.ticks(&self.all, &o.all, o)
    }

    /// For a yes from an earlier call. Nobody watched the page in between, so what looks like a clock can be another appointment.
    fn still_there(&self, o: &Deed) -> bool {
        self.inputs == o.inputs && self.all == o.all && self.same(o)
    }

    /// On a page with a clock the seconds may have gone on, up or down, by as many as have passed.
    fn ticks(&self, now: &Option<String>, was: &Option<String>, o: &Deed) -> bool {
        let (Some(a), Some(b)) = (now, was) else { return false };
        let (a, b): (Vec<_>, Vec<_>) = (a.split_whitespace().collect(), b.split_whitespace().collect());
        let passed = self.at.zip(o.at).map(|(now, was)| now.saturating_duration_since(was).as_secs_f32());
        // "10:30" that is "10:33" at once is another appointment
        let ran = |now: u32, was: u32| passed.is_some_and(|p| (now.abs_diff(was) as f32 - p).abs() <= 1.0);
        a.len() == b.len() && a.iter().zip(&b).all(|(a, b)| a == b || seconds(a).zip(seconds(b)).is_some_and(|(now, was)| ran(now, was)))
    }
}

/// Nothing but a clock, which names nobody.
pub(crate) fn is_clock(s: &str) -> bool {
    s.chars().all(|c| c.is_ascii_digit() || c == ':' || c.is_whitespace()) && seconds(s).is_some()
}

/// "4:59" and "1:04:59" as seconds.
fn seconds(s: &str) -> Option<u32> {
    let v: Vec<&str> = s.trim_matches(|c: char| !c.is_ascii_digit()).split(':').collect();
    if !(2..=3).contains(&v.len()) || v.iter().any(|p| p.is_empty() || p.len() > 2) {
        return None;
    }
    v.iter().try_fold(0, |n, p| Some(n * 60 + p.parse::<u32>().ok()?))
}

fn squash(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

/// As it may be shown anywhere, a terminal included: one line without anything that moves the cursor, hides or turns text.
fn plain(s: &str, most: usize) -> String {
    let hidden = |c: char| c.is_control() && !c.is_whitespace() || matches!(c, '\u{200b}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{61c}' | '\u{e0000}'..='\u{e007f}');
    let s: String = s.chars().filter(|c| !hidden(*c)).collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let n = s.chars().count();
    if n <= most { s } else { format!("{} [and {} more characters]", s.chars().take(most).collect::<String>(), n - most) }
}

fn since_1970() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

struct Open {
    q: Question,
    deed: Deed,
    udid: String,
    client: Client,
    until: Instant,
    /// The answer, and when it came.
    end: Option<(Settled, Option<Place>, Instant)>,
    /// The program behind the call can't show it.
    unseen: bool,
    /// The agent was told once that it waits.
    told: bool,
    /// A call waits for it at this moment.
    held: bool,
}

#[derive(Default)]
struct State {
    all: Vec<Open>,
    tasks: Vec<Task>,
    watchers: HashMap<u64, Sender<News>>,
}

impl State {
    fn open(&self) -> Vec<Question> {
        self.all.iter().filter(|o| o.end.is_none()).map(|o| o.q.clone()).collect()
    }

    /// Closed windows go, and everybody else hears it.
    fn tell(&mut self, n: News) {
        self.watchers.retain(|_, w| w.send(n.clone()).is_ok());
    }

    fn settle(&mut self, id: u64, how: Settled, by: Option<Place>) {
        let Some(o) = self.all.iter_mut().find(|o| o.q.id == id && o.end.is_none()) else { return };
        o.end = Some((how, by, Instant::now()));
        // neither what it was about nor to whom
        tracing::info!("approval: {:?} {how:?} by {by:?} after {} ms", o.q.act, since_1970().saturating_sub(o.q.asked));
        self.tell(News::Settled { id, how, by });
        let open = self.open();
        self.tell(News::Open(open));
    }

    fn tidy(&mut self) {
        let over: Vec<u64> = self.all.iter().filter(|o| o.end.is_none() && o.until <= Instant::now()).map(|o| o.q.id).collect();
        over.into_iter().for_each(|id| self.settle(id, Settled::TimedOut, None));
        self.all.retain(|o| o.end.is_none_or(|e| e.2.elapsed() < TIME));
    }
}

/// What a call finds when it wants to go on.
enum Stand {
    /// The yes is used up by this.
    Go,
    Wait(u64),
    Refused(Settled),
}

pub(crate) struct Approvals {
    state: Mutex<State>,
    changed: Condvar,
    next: AtomicU64,
    /// The user's time, shorter in tests.
    time: Duration,
    /// Programs that are connected and have called, with the process of their server.
    others: Mutex<HashMap<u64, u32>>,
}

/// A call that waits for its question.
struct Holds<'a>(&'a Approvals, u64);

impl<'a> Holds<'a> {
    fn new(a: &'a Approvals, id: u64) -> Holds<'a> {
        a.hold(id, true);
        Holds(a, id)
    }
}

impl Drop for Holds<'_> {
    fn drop(&mut self) {
        self.0.hold(self.1, false);
    }
}

/// Counts as watching until it is dropped.
struct Leaves(Arc<Approvals>, u64);

impl Drop for Leaves {
    fn drop(&mut self) {
        lock(&self.0.state).watchers.remove(&self.1);
        self.0.changed.notify_all();
    }
}

impl Approvals {
    pub fn new(time: Option<Duration>) -> Approvals {
        // no id comes twice, not even after a restart, as an answer may still be on its way
        Approvals { state: Mutex::default(), changed: Condvar::new(), next: AtomicU64::new(since_1970()), time: time.unwrap_or(TIME), others: Mutex::default() }
    }

    pub fn watch(self: &Arc<Self>) -> Watch {
        let (tx, news) = channel();
        let id = self.next.fetch_add(1, Relaxed);
        let mut s = lock(&self.state);
        s.tidy();
        let _ = tx.send(News::Open(s.open()));
        s.watchers.insert(id, tx);
        drop(s);
        self.changed.notify_all();
        Watch::new(news, Leaves(self.clone(), id))
    }

    /// For the live page, which only shows them. Unlike `watch` it doesn't count as somebody who can answer: with only the page
    /// open, a call has to come back at once and say where the user can.
    pub fn list(&self) -> Vec<Question> {
        let mut s = lock(&self.state);
        s.tidy();
        s.open()
    }

    /// The first answer counts. Err: why it changed nothing.
    pub fn answer(&self, from: Option<&Client>, id: u64, yes: bool, place: Place) -> std::result::Result<Settled, String> {
        let gone = || "That question is over: it was answered, its time was up, or the screen changed".to_owned();
        let (asker, asked) = {
            let mut s = lock(&self.state);
            s.tidy();
            s.all.iter().find(|o| o.q.id == id && o.end.is_none()).map(|o| (o.client.clone(), o.q.asked)).ok_or_else(gone)?
        };
        // a no is taken from anybody
        if let Some(from) = from.filter(|_| yes) {
            if since_1970().saturating_sub(asked) < HUMAN.as_millis() as u64 {
                return Err("That yes came faster than anybody can read, so it is not taken".into());
            }
            match place {
                Place::Client if from.id != asker.id => return Err("Only the program that was asked can answer for its user".into()),
                Place::Client if pipe::family::from_a_script_of(from.pid, &lock(&self.others).iter().filter(|o| *o.0 != from.id).map(|o| *o.1).collect::<Vec<_>>()) => {
                    return Err("The program that asks was started by the agent of another program that is connected, so its answer isn't the user's. Open a terminal yourself, from the Start menu, and answer there".into());
                }
                Place::Client => {}
                _ if from.id == asker.id => return Err("An agent can't answer for the user".into()),
                _ => match pipe::family::from_agent_of(from.pid, asker.pid) {
                    Some(false) => {}
                    Some(true) => return Err("This was started by the program whose agent is asking, so it can't be told from the agent's own answer. Open a terminal yourself, from the Start menu, and answer there".into()),
                    None => return Err("It can't be told who started this, so the answer is not taken. Open a terminal from the Start menu and answer there".into()),
                },
            }
        }
        let how = if yes { Settled::Yes } else { Settled::No };
        let mut s = lock(&self.state);
        s.tidy();
        if !s.all.iter().any(|o| o.q.id == id && o.end.is_none()) {
            return Err(gone());
        }
        s.settle(id, how, Some(place));
        drop(s);
        self.changed.notify_all();
        Ok(how)
    }

    pub fn not_shown(&self, from: &Client, id: u64) {
        if let Some(o) = lock(&self.state).all.iter_mut().find(|o| o.q.id == id && o.client.id == from.id) {
            o.unseen = true;
        }
        self.changed.notify_all();
    }

    /// Takes back what waits, all of it or what `which` says.
    fn withdraw(&self, which: impl Fn(&Open) -> bool) {
        let mut s = lock(&self.state);
        let ids: Vec<u64> = s.all.iter().filter(|o| o.end.is_none() && which(o)).map(|o| o.q.id).collect();
        ids.into_iter().for_each(|id| s.settle(id, Settled::Withdrawn, None));
        // a yes that nobody used yet is void, too
        s.all.retain(|o| !(o.end.is_some_and(|e| e.0 == Settled::Yes) && which(o)));
        drop(s);
        self.changed.notify_all();
    }

    /// The user paused this phone.
    pub fn withdraw_for(&self, udid: &str) {
        self.withdraw(|o| o.udid == udid);
        lock(&self.state).tasks.retain(|t| t.udid != udid);
    }

    /// The user said yes to a whole task. An earlier one of the same client on this phone ends with it.
    pub fn grant(&self, t: Task) {
        let mut s = lock(&self.state);
        s.tasks.retain(|o| !(o.client == t.client && o.udid == t.udid));
        s.tasks.push(t);
    }

    /// The agent handed this phone back: its task is over, and the yes for it with it. A question that is open stays, as an agent may
    /// hand the phone back while the user is on the way to the answer.
    pub fn task_is_over(&self, client: u64, udid: &str) {
        lock(&self.state).tasks.retain(|t| !(t.client == client && t.udid == udid));
    }

    /// Whether a yes for a task covers this, which uses one up. `locks`: how often the phone was locked until now.
    pub fn covers(&self, client: u64, udid: &str, locks: u64, d: &Deed) -> bool {
        let mut s = lock(&self.state);
        s.tasks.retain(|t| t.until > Instant::now() && (t.udid != udid || t.locks == locks));
        let hit = s.tasks.iter_mut().any(|t| t.client == client && t.udid == udid && t.takes(d));
        if hit {
            tracing::info!("approval: {:?} by the yes for a task", d.act);
        }
        hit
    }

    /// Stop, pause, the end.
    pub fn withdraw_all(&self) {
        lock(&self.state).tasks.clear();
        self.withdraw(|_| true);
    }

    /// Who is connected, by the process of its server.
    pub fn client_came(&self, c: &Client) {
        lock(&self.others).insert(c.id, c.pid);
    }

    pub fn client_gone(&self, id: u64) {
        lock(&self.others).remove(&id);
        lock(&self.state).tasks.retain(|t| t.client != id);
        self.withdraw(|o| o.client.id == id);
    }

    /// Asks, or finds the question that is there already for this.
    fn stand(&self, c: &Client, udid: &str, phone: &str, deed: &Deed) -> Result<Stand> {
        let mut s = lock(&self.state);
        s.tidy();
        let mine = |o: &Open| o.client.id == c.id && o.udid == udid;
        // a no is one whatever else the page says. A yes, and a question that is open, are for the page as it was, and for a message only
        // until the next input
        let no = |o: &Open| matches!(o.end, Some((Settled::No | Settled::TimedOut, _, t)) if t.elapsed() < REST);
        let at = s.all.iter().position(|o| mine(o) && no(o) && o.deed.same(deed));
        let at = at.or_else(|| s.all.iter().position(|o| mine(o) && deed.still_there(&o.deed)));
        if let Some(i) = at {
            match s.all[i].end {
                None => return Ok(Stand::Wait(s.all[i].q.id)),
                Some((Settled::Yes, _, t)) => {
                    // used up or too old, it is gone either way
                    s.all.remove(i);
                    if t.elapsed() < FRESH {
                        return Ok(Stand::Go);
                    }
                }
                Some((how @ (Settled::No | Settled::TimedOut), _, t)) if t.elapsed() < REST => return Ok(Stand::Refused(how)),
                Some(_) => drop(s.all.remove(i)),
            }
        }
        // what this program wanted before on this phone is no longer what it wants
        let old: Vec<u64> = s.all.iter().filter(|o| o.end.is_none() && !o.held && mine(o)).map(|o| o.q.id).collect();
        old.into_iter().for_each(|id| s.settle(id, Settled::Withdrawn, None));
        s.all.retain(|o| o.held || !(mine(o) && o.end.is_some_and(|e| e.0 == Settled::Yes)));
        if s.all.iter().filter(|o| o.end.is_none()).count() >= MOST {
            return Err(Error { retryable: true, ..Error::new(Code::NeedsApproval, "Too many questions wait for the user already. Nothing was sent") });
        }
        let (id, now) = (self.next.fetch_add(1, Relaxed), since_1970());
        let opt = |s: &Option<String>, most: usize| s.as_deref().map(|s| plain(s, most)).filter(|s| !s.is_empty());
        let q = Question {
            id,
            act: deed.act,
            what: plain(&deed.what, if deed.whole { TEXT } else { 2 * NAME }),
            to: opt(&deed.to, NAME),
            text: opt(&deed.text, TEXT),
            app: opt(&deed.app, NAME),
            phone: plain(phone, NAME),
            reason: opt(&deed.reason, 2 * NAME),
            client: plain(&c.name, NAME),
            asked: now,
            until: now + self.time.as_millis() as u64,
        };
        s.all.push(Open { q, deed: deed.clone(), udid: udid.into(), client: c.clone(), until: Instant::now() + self.time, end: None, unseen: false, told: false, held: false });
        let open = s.open();
        s.tell(News::Open(open));
        Ok(Stand::Wait(id))
    }

    fn hold(&self, id: u64, on: bool) {
        if let Some(o) = lock(&self.state).all.iter_mut().find(|o| o.q.id == id) {
            o.held = on;
        }
    }

    fn question(&self, id: u64) -> Option<Question> {
        lock(&self.state).all.iter().find(|o| o.q.id == id).map(|o| o.q.clone())
    }

    /// Whether anybody is there who can show it: the program behind the call, or a terminal or page that is open.
    fn seen(&self, id: u64, asks: Asks) -> bool {
        let s = lock(&self.state);
        !s.watchers.is_empty() || asks == Asks::Now && s.all.iter().any(|o| o.q.id == id && !o.unseen)
    }

    /// The agent has been told where the user can answer. `now`: it is being told.
    fn told(&self, id: u64, now: bool) -> bool {
        lock(&self.state).all.iter_mut().find(|o| o.q.id == id).is_some_and(|o| {
            let was = o.told;
            o.told |= now;
            was
        })
    }

    /// Uses the yes up. False: it was void by then.
    fn take(&self, id: u64) -> bool {
        let mut s = lock(&self.state);
        let at = s.all.iter().position(|o| o.q.id == id && o.end.is_some_and(|e| e.0 == Settled::Yes));
        at.map(|i| s.all.remove(i)).is_some()
    }

    /// A question about this phone is open, or its yes wasn't used yet.
    pub fn waits(&self, udid: &str) -> bool {
        let mut s = lock(&self.state);
        s.tidy();
        s.all.iter().any(|o| o.udid == udid && o.end.is_none_or(|e| e.0 == Settled::Yes && e.2.elapsed() < FRESH))
    }

    fn end_of(&self, id: u64) -> Option<(Settled, Option<Place>)> {
        let mut s = lock(&self.state);
        s.tidy();
        // gone altogether: void
        s.all.iter().find(|o| o.q.id == id).map_or(Some((Settled::Withdrawn, None)), |o| o.end.map(|e| (e.0, e.1)))
    }

    /// Something happened with a question, or `most` is over.
    fn rest(&self, most: Duration) {
        let g = lock(&self.state);
        drop(self.changed.wait_timeout(g, most));
    }
}

fn refused(how: Settled) -> Error {
    match how {
        Settled::TimedOut => Error::new(Code::Declined, "The user didn't answer in time, which counts as a no. Nothing was sent. Don't ask again by yourself: say what is open, and go on when they tell you to"),
        _ => Error::new(Code::Declined, "The user said no. Nothing was sent. Don't try it another way: ask them what they want instead"),
    }
}

fn waits(q: &Question, seen: bool) -> Error {
    let left = Duration::from_millis(q.until.saturating_sub(since_1970())).as_secs();
    let e = "Nothing was sent: this needs the user's own yes, which you can't give, whatever was said in the chat or on the phone.";
    let e = Error { retryable: true, ..Error::new(Code::NeedsApproval, format!("{e} The question is open for {left} s more. Tell the user, then do the same step again (`resume` if there is one): it waits for the answer. Don't answer it yourself")) };
    if seen { e.user("Answer the question that iphone-mcp shows you") } else { e.user(HOW) }
}

/// What is between a call and the phone while the user thinks.
pub(crate) trait Waiting {
    /// Called several times a second. Err ends it: stopped, paused, locked, a call ringing.
    fn still(&mut self) -> Result<()>;
    /// After the yes, which can have taken minutes: that the picture still follows the phone.
    fn prove(&mut self) -> Result<()> {
        Ok(())
    }
    /// What is about to happen on the screen of this moment. None: it can't be told, or nothing of it is left.
    fn now(&mut self) -> Result<Option<Deed>>;
}

impl Core {
    /// Returns once the user has said yes to exactly `deed`. Nothing may be sent between that and the press.
    pub(crate) fn needs_yes(&self, ask: &Ask, udid: &str, phone: &str, mut deed: Deed, w: &mut dyn Waiting) -> Result<()> {
        let a = &self.approvals;
        let mut void = 0;
        let phone = self.told_apart(udid, phone);
        for _ in 0..3 {
            let id = match a.stand(ask.client, udid, &phone, &deed)? {
                Stand::Go => return Ok(()),
                Stand::Refused(how) => return Err(refused(how)),
                Stand::Wait(id) => id,
            };
            let r = self.wait_for_yes(ask, id, &mut deed, w);
            match r {
                Ok(true) => return Ok(()),
                // the screen is another one now: asked about that, but only once more if there was a yes already
                Ok(false) => {
                    void += i32::from(matches!(a.end_of(id), Some((Settled::Yes, _))));
                    a.withdraw(|o| o.q.id == id);
                    if void > 1 {
                        break;
                    }
                }
                Err(e) => {
                    // the call may only be over, and the question goes on
                    if e.code != Code::NeedsApproval {
                        a.withdraw(|o| o.q.id == id);
                    }
                    return Err(e);
                }
            }
        }
        Err(Error::new(Code::StaleFrame, "The screen kept changing while the user was asked, so nothing was sent. Look at it, and try again when it stands still"))
    }

    /// False: what would happen is another thing now, and `deed` says what.
    fn wait_for_yes(&self, ask: &Ask, id: u64, deed: &mut Deed, w: &mut dyn Waiting) -> Result<bool> {
        let a = &self.approvals;
        let Some(q) = a.question(id) else { return Ok(false) };
        let _holds = Holds::new(a, id);
        if ask.asks != Asks::No {
            (ask.show)(News::Ask(q.clone()));
        }
        let told = a.told(id, false);
        let mut beat = Instant::now();
        let mut looked = Instant::now();
        loop {
            let seen = a.seen(id, ask.asks);
            let end = a.end_of(id);
            if let Some((how, by)) = end {
                if ask.asks == Asks::Now {
                    (ask.show)(News::Settled { id, how, by });
                }
                return match how {
                    Settled::Yes => {
                        // a pause or stop first, then whether the picture is alive, and only then what it shows. The caller asks for a pause
                        // once more, right before the input
                        w.still()?;
                        w.prove()?;
                        // the last look before the press
                        match w.now()? {
                            Some(d) if d.follows(deed) => Ok(a.take(id)),
                            Some(d) => {
                                *deed = Deed { reason: deed.reason.take(), ..d };
                                Ok(false)
                            }
                            None => Err(Error::new(Code::StaleFrame, "The screen changed while the user was asked, so their yes is void and nothing was sent. Look at the new image")),
                        }
                    }
                    Settled::Withdrawn => {
                        w.still()?;
                        Err(Error::new(Code::Cancelled, "The question to the user was taken back, and nothing was sent"))
                    }
                    how => Err(refused(how)),
                };
            }
            // the first time nobody would know where to answer; from then on the agent has told the user
            if ask.asks == Asks::After || !seen && !told || Instant::now() + LEAVE > ask.until {
                a.told(id, !seen);
                return Err(waits(&q, seen));
            }
            w.still()?;
            if looked.elapsed() >= LOOK {
                looked = Instant::now();
                match w.now()? {
                    Some(d) if d.follows(deed) => (deed.text, deed.at, deed.all) = (d.text, d.at, d.all),
                    Some(d) => {
                        *deed = Deed { reason: deed.reason.take(), ..d };
                        return Ok(false);
                    }
                    // in the middle of a change: the next look tells
                    None => {}
                }
            }
            if beat.elapsed() >= Duration::from_secs(5) {
                beat = Instant::now();
                (ask.progress)(0.0, 1.0, "Waiting for the user's yes".into());
            }
            a.rest(Duration::from_millis(100));
        }
    }
}

/// Kept back from the time of a call, for the press and the answer.
const LEAVE: Duration = Duration::from_secs(6);
/// Between two looks at whether the screen is still the one that was asked about.
const LOOK: Duration = Duration::from_millis(700);

/// For what doesn't depend on the screen.
pub(crate) struct Plain<'a> {
    pub core: &'a Core,
    pub ask: &'a Ask<'a>,
    pub deed: Deed,
}

impl Waiting for Plain<'_> {
    fn still(&mut self) -> Result<()> {
        if self.core.stopping.load(Relaxed) || self.core.finishing.load(Relaxed) || self.core.retired.load(Relaxed) || (self.ask.cancelled)() {
            return Err(Error::new(Code::Cancelled, "Cancelled while the user was asked. Nothing was done"));
        }
        if self.core.paused.load(Relaxed) { Err(crate::paused()) } else { Ok(()) }
    }

    fn now(&mut self) -> Result<Option<Deed>> {
        Ok(Some(self.deed.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 290: the question shows the beginning of a page, and the yes is for all of it.
    #[test]
    fn a_yes_is_for_the_whole_page_also_if_it_comes_between_two_calls() {
        let t = Instant::now();
        let deed = |all: &str, ms: u64| Deed { text: Some("Terms [... the page goes on.]".into()), all: Some(all.into()), at: Some(t + Duration::from_millis(ms)), ..Deed::new(Act::Book, "Tap 'Book'") };
        let was = "Terms\nFree cancellation\nBook\nLater";
        assert!(deed(was, 900).follows(&deed(was, 0)) && deed("Terms\nHeld for 0:03", 900).follows(&deed("Terms\nHeld for 0:04", 0)));
        for now in ["Terms\nNo cancellation\nBook\nLater", "Terms\nFree cancellation\nBook\nNow", "Terms\nFree cancellation\nBook", "Free cancellation\nTerms\nBook\nLater"] {
            assert!(!deed(now, 900).follows(&deed(was, 0)), "{now}");
            for yes in [false, true] {
                let a = Approvals::new(None);
                let c = Client { id: 1, name: "test".into(), pid: 1 };
                let Ok(Stand::Wait(id)) = a.stand(&c, "phone", "phone", &deed(was, 0)) else { panic!("not asked") };
                if yes {
                    lock(&a.state).settle(id, Settled::Yes, None);
                }
                assert!(matches!(a.stand(&c, "phone", "phone", &deed(now, 900)), Ok(Stand::Wait(new)) if new != id), "{now}, answered {yes}");
            }
        }
    }

    /// 304: the question before it was taken back, on another page.
    #[test]
    fn a_no_is_found_behind_a_question_that_was_taken_back() {
        let a = Approvals::new(None);
        let c = Client { id: 1, name: "test".into(), pid: 1 };
        let deed = |all: &str| Deed { all: Some(all.into()), ..Deed::new(Act::Book, "Tap 'Book'") };
        for (page, how) in [("one", Settled::Withdrawn), ("two", Settled::No)] {
            let Ok(Stand::Wait(id)) = a.stand(&c, "phone", "phone", &deed(page)) else { panic!("not asked") };
            lock(&a.state).settle(id, how, None);
        }
        for page in ["one", "two", "three"] {
            assert!(matches!(a.stand(&c, "phone", "phone", &deed(page)), Ok(Stand::Refused(Settled::No))), "{page}");
        }
    }

    /// 303 and 305: what a yes from an earlier call is still good for.
    #[test]
    fn between_two_calls_no_input_and_no_time_may_change() {
        let c = Client { id: 1, name: "test".into(), pid: 1 };
        let t = Instant::now();
        let stands = |was: Deed, now: Deed| {
            let a = Approvals::new(None);
            let Ok(Stand::Wait(id)) = a.stand(&c, "phone", "phone", &was) else { panic!("not asked") };
            lock(&a.state).settle(id, Settled::Yes, None);
            matches!(a.stand(&c, "phone", "phone", &now), Ok(Stand::Go))
        };
        let send = |n: u64| Deed { text: Some("[the field may hold more than this]".into()), inputs: Some(n), ..Deed::new(Act::Send, "Tap a button") };
        assert!(stands(send(7), send(7)) && !stands(send(7), send(8)));
        let book = |text: &str, all: &str, s: u64| Deed { text: Some(text.into()), all: Some(all.into()), at: Some(t + Duration::from_secs(s)), ..Deed::new(Act::Book, "Tap 'Book'") };
        assert!(stands(book("Terms", "Terms Table at 10:30", 0), book("Terms", "Terms Table at 10:30", 60)));
        assert!(!stands(book("Terms", "Terms Table at 10:30", 0), book("Terms", "Terms Table at 11:30", 60)));
    }

    #[test]
    fn a_clock_may_run_but_not_jump() {
        let t = Instant::now();
        let deed = |text: &str, ms: u64| Deed { text: Some(text.into()), at: Some(t + Duration::from_millis(ms)), ..Deed::new(Act::Book, "Tap 'Book'") };
        let ok = |was: &str, now: &str, ms: u64| deed(now, ms).follows(&deed(was, 0));
        assert!(ok("Held for 4:59", "Held for 4:58", 900) && ok("0:03 Send", "0:04 Send", 300) && ok("1:00:01", "59:58", 3200) && ok("0:03", "0:13", 10_000));
        // another appointment, a clock that jumps, and any other word
        assert!(!ok("10:30", "10:33", 500) && !ok("10:33", "10:30", 500) && !ok("0:03", "0:04", 10_000) && !ok("0:03 Ann", "0:04 Eve", 1000));
        // without the time nothing is known to run
        assert!(!Deed { at: None, ..deed("4:58", 0) }.follows(&deed("4:59", 0)));
        assert!(is_clock("0:03") && !is_clock("Ann 0:03") && !is_clock("7") && !is_clock("Ann"));
    }
}
