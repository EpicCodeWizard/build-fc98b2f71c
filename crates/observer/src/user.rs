//! The user's own hands on the phone, from the live page. They have the phone's turn for as long as it lasts, as a batch has it,
//! so there is still one writer. Agents get nothing of the phone meanwhile, and nothing that anybody knew about its screen
//! holds afterwards: the user may have left anything open.

use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::time::{Duration, Instant};

use pipe::Answer;
use proto::wire::Call;
use proto::*;

use crate::awake::Phone;
use crate::unit::Unit;
use crate::{Core, lock};

/// For a batch that was just paused to end.
const TURN: Duration = Duration::from_secs(20);
/// Before the first press the pointer moves a little and rests so long. Right after AssistiveTouch was turned on the phone took
/// the first click twice, once at a wrong place, and with this it did not (3 of 3 tries on one phone).
const SETTLE: Duration = Duration::from_millis(500);
/// That movement, as a part of the width: about 8 points.
const STIR: f64 = 0.02;

#[derive(Default)]
pub(crate) struct Own {
    /// The user has the phone, or is about to.
    pub on: Arc<AtomicBool>,
    /// Control was paused by that. It lasts until `resume`, also when they gave the phone back.
    pub paused_so: AtomicBool,
    /// Goes up before it begins and before it ends: a call that finds another number, or the phone in the user's hands, has
    /// seen something of their time.
    times: AtomicU64,
    /// The picture the user looks at: its size, and quarter turns from portrait to it.
    pub shown: Mutex<Option<((u32, u32), u8)>>,
    /// The phone they have.
    pub phone: Mutex<Option<String>>,
}

fn theirs() -> Error {
    Error::new(Code::ControlPaused, "The user has the iPhone in their own hands now, so nothing is sent and nothing of it is given. Only they can end that: don't go on").user("Give the iPhone back on the page, then run `iphone-mcp resume` in a terminal")
}

/// Tells nothing of the phone.
fn harmless(c: &Call) -> bool {
    matches!(c, Call::Phones(_) | Call::Scripts { .. } | Call::Device { cmd: DeviceCmd::Jobs | DeviceCmd::LastBatch, .. })
}

impl Own {
    pub fn is_on(&self) -> bool {
        self.on.load(SeqCst)
    }

    /// Before a call. The number goes to `after`.
    pub fn before(&self, c: &Call) -> Result<Option<u64>> {
        let free = harmless(c);
        // in this order: if it begins in between, `after` finds another number
        let n = self.times.load(SeqCst);
        if self.is_on() && !free { Err(theirs()) } else { Ok((!free).then_some(n)) }
    }

    /// Whatever a call found out while the user took the phone stays here.
    pub fn after(&self, n: Option<u64>, r: Result<Answer>) -> Result<Answer> {
        if n.is_none_or(|n| !self.is_on() && n == self.times.load(SeqCst)) {
            return r;
        }
        let e = theirs();
        Err(Error { detail: format!("{}. What this call had done until then, `device` with action `last_batch` tells", e.detail), ..e })
    }

    /// Who paused it, and what ends that: a pause that came with taking the phone was no word about the agent, and the user may
    /// not think of it any more.
    pub fn name_the_pause(&self, r: &mut Result<Answer>) {
        if !self.paused_so.load(SeqCst) || self.is_on() {
            return;
        }
        const WHY: &str = "The user took the iPhone in their own hands on the live page and gave it back. That paused control, and it stays so until they end it: tell them, and don't go on before";
        const HOW: &str = "To let the AI go on, run `iphone-mcp resume` in a terminal";
        match r {
            Err(e) if e.code == Code::ControlPaused => (e.detail, e.user_action) = (WHY.into(), Some(HOW.into())),
            Ok(a) if a.body["failed"]["error"]["code"] == "control_paused" => {
                a.body["failed"]["error"]["detail"] = WHY.into();
                a.body["failed"]["error"]["user_action"] = HOW.into();
            }
            _ => {}
        }
    }
}

fn say(e: Error) -> String {
    match e.user_action {
        Some(u) => format!("{}. {u}.", e.detail.trim_end_matches('.')),
        None => format!("{}.", e.detail.trim_end_matches('.')),
    }
}

struct Lane {
    c: Arc<Core>,
    u: Arc<Unit>,
    hands: Arc<dyn phone::Hands>,
    since: Instant,
    /// How often the phone had stopped being open when it began.
    left: u64,
    turned: Option<u8>,
    at: phone::Point,
    note: Option<String>,
    /// The page shows nothing of the phone, and everything was let go of for that.
    blind: bool,
    /// When it was stirred, and on which Bluetooth connection.
    stirred: (Instant, u64),
    /// The PC can be a touch screen for this iPhone.
    can_touch: bool,
    /// The page's fingers are the phone's: no pointer.
    touch: bool,
    switching: Option<Switching>,
}

/// On the way from the pointer to fingers or back. Not waited for in one go: `beat` has to go on asking whether it is over.
struct Switching {
    fingers: bool,
    until: Instant,
    /// Since when the phone listens.
    heard: Option<Instant>,
}

impl Core {
    /// The phones that could be taken now, by name, for the user to choose. (id, name)
    pub(crate) fn to_take(self: &Arc<Self>) -> Vec<(String, String)> {
        self.host.first_look(crate::FIRST_LOOK);
        let mut v: Vec<_> = self.infos().into_iter().filter(|p| p.state >= PhoneState::DriverReady).map(|p| (p.id, p.name)).collect();
        v.sort_by(|a, b| (&a.1, &a.0).cmp(&(&b.1, &b.0)));
        // two of the same name are told apart by the end of their id, which is no secret on its own
        let names: Vec<String> = v.iter().map(|p| p.1.clone()).collect();
        for (id, name) in &mut v {
            if names.iter().filter(|n| *n == name).count() > 1 {
                let tail: String = id.chars().skip(id.chars().count().saturating_sub(4)).collect();
                *name = format!("{name} ({tail})");
            }
        }
        v
    }

    pub(crate) fn take(self: &Arc<Self>, which: Option<&str>) -> std::result::Result<Box<dyn view::Hands>, String> {
        if self.stopping.load(SeqCst) || self.retired.load(SeqCst) || self.finishing.load(SeqCst) {
            return Err("iphone-mcp ends.".into());
        }
        if !self.paused.load(SeqCst) {
            return Err("Control has to be paused first.".into());
        }
        // first the number: a call that ends because of the other must not find the old one
        self.own.times.fetch_add(1, SeqCst);
        if self.own.on.swap(true, SeqCst) {
            return Err("Another page has control already.".into());
        }
        *lock(&self.own.shown) = None;
        // from here on no call gets anything, and whatever goes wrong has to end that again
        match self.get_ready(which) {
            Ok((u, hands, left)) => {
                self.by_user("take control");
                let now = Instant::now();
                let link = u.connection_now();
                let can_touch = u.may_touch().is_ok() && self.host.scan().iter().any(|s| s.udid == u.udid && s.cable);
                let mut l = Box::new(Lane { c: self.clone(), u, hands, since: now, left, turned: None, at: (0.5, 0.5), note: None, blind: false, stirred: (now, link), can_touch, touch: false, switching: None });
                // dropped by an error, it gives the phone back
                l.stir().map_err(say)?;
                Ok(l)
            }
            Err(e) => {
                self.own.times.fetch_add(1, SeqCst);
                self.own.on.store(false, SeqCst);
                Err(say(e))
            }
        }
    }

    fn get_ready(self: &Arc<Self>, which: Option<&str>) -> Result<(Arc<Unit>, Arc<dyn phone::Hands>, u64)> {
        self.host.first_look(crate::FIRST_LOOK);
        *lock(&self.status) = self.infos();
        let named = which.filter(|w| lock(&self.status).iter().any(|p| p.id == *w)).map(|w| self.unit(w));
        let u = named.or_else(|| if which.is_none() { self.at_rest() } else { None }).ok_or_else(|| {
            Error::new(Code::NoPhone, "This iPhone is not ready for it").user("Connect it and unlock it. If it was never set up on this PC, ask an AI to set it up, or see the README")
        })?;
        // letting go can talk to a phone, and nobody has to wait for the list meanwhile
        let all: Vec<_> = lock(&self.units).values().cloned().collect();
        for u in all {
            u.take_from_all();
            // the user's part is not for the video, so it ends before that begins
            if u.eyes.recording().is_some() {
                u.stop_recording(crate::hold::ENDED);
            }
        }
        self.screen_ready(&u)?;
        let end = Instant::now() + TURN;
        let turn = u.my_turn(&|| Instant::now() > end || self.stopping.load(SeqCst))?;
        match u.awake.may_start() {
            Phone::Open => {}
            p => return Err(u.why_shut(crate::awake::refused(p))),
        }
        // also in case this process dies while the user has it
        self.nothing_is_known(&u);
        u.keep_private();
        // starts the pictures, and waits until one shows that the lock screen is gone
        u.until_open(&|| self.stopping.load(SeqCst))?;
        let left = u.awake.left();
        self.heed_question(&u, true, &|| self.stopping.load(SeqCst))?;
        let hands = u.users_hands([self.own.on.clone(), self.stopping.clone(), self.retired.clone()])?;
        *lock(&self.own.phone) = Some(u.udid.clone());
        // `Lane` gives it back
        std::mem::forget(turn);
        Ok((u, hands, left))
    }

    /// As after a start: a picture goes to an agent only once it is proven what shows.
    fn nothing_is_known(&self, u: &Unit) {
        u.forget_the_screen();
        for m in lock(&self.clients).values_mut() {
            m.sights.remove(&u.udid);
            // what did nothing then may do something now
            (m.dud, m.silent) = (None, None);
        }
    }
}

impl Lane {
    /// Moves only: nothing is pressed.
    fn stir(&mut self) -> Result<()> {
        let (x, y) = self.at;
        self.hands.live_to((if x > 0.5 { x - STIR } else { x + STIR }, y))?;
        self.hands.live_to((x, y))?;
        self.stirred = (Instant::now(), self.u.connection_now());
        Ok(())
    }

    /// Before a press. The page's queue waits meanwhile, and nothing of it is lost.
    fn settled(&mut self) -> Result<()> {
        if self.stirred.1 != self.u.connection_now() {
            self.stir()?;
        }
        while self.stirred.0.elapsed() < SETTLE && self.c.own.is_on() && !self.c.stopping.load(SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    /// The switch on the page. Begins it, and `beat` sees it through.
    fn switch(&mut self, fingers: bool) {
        self.hands.release_all();
        if fingers == self.touch && self.switching.is_none() || fingers && !self.can_touch {
            return;
        }
        let r = if fingers { self.u.may_touch().and_then(|()| self.u.touch_on()) } else { self.u.touch_off() };
        match r {
            Ok(()) => self.switching = Some(Switching { fingers, until: Instant::now() + self.u.cfg.pace.reconnect, heard: None }),
            // the pointer comes back, or was never away
            Err(e) => {
                self.note = Some(say(e));
                (self.touch, self.switching) = (false, Some(Switching { fingers: false, until: Instant::now() + self.u.cfg.pace.reconnect, heard: None }));
            }
        }
    }

    /// False: the phone listens to nothing just now, and that is no reason to end.
    fn switched(&mut self) -> std::result::Result<bool, String> {
        let Some(s) = &mut self.switching else { return Ok(true) };
        let there = self.hands.ready() && self.hands.touches() == s.fingers;
        if there {
            let heard = *s.heard.get_or_insert_with(Instant::now);
            // the first finger is lost if it comes sooner
            if s.fingers && heard.elapsed() < crate::touch::FIRST {
                return Ok(false);
            }
            self.touch = s.fingers;
            self.switching = None;
            return Ok(true);
        }
        s.heard = None;
        if Instant::now() < s.until {
            return Ok(false);
        }
        if s.fingers {
            self.note = Some("The iPhone did not listen to the touch screen, so it gets its pointer back.".into());
            self.switch(false);
            return Ok(false);
        }
        Err("The iPhone doesn't listen to this PC any more. Check Bluetooth on the iPhone.".into())
    }

    /// Err: it was locked, or its display went off, at any moment since the control began, or nobody can tell. What is down has
    /// been let go of by then, on the thread that heard of it.
    fn open(&self) -> std::result::Result<(), String> {
        if self.u.awake.now() == Phone::Open && self.u.awake.left() == self.left {
            return Ok(());
        }
        Err(if self.u.awake.is_mute() {
            "The iPhone doesn't say whether it is locked, so your control has ended.".into()
        } else {
            "The iPhone was locked, or its display went off. Unlock it, then take control again.".into()
        })
    }
}

impl view::Hands for Lane {
    fn act(&mut self, i: Option<view::Input>) -> std::result::Result<bool, String> {
        // without a picture nobody can know where they press
        let Some((size, turns)) = *lock(&self.c.own.shown) else {
            // but what is down comes up all the same, also if `beat` has not seen yet that the picture is gone
            if matches!(i, Some(view::Input::LetGo | view::Input::Buttons { down: 0, .. } | view::Input::Keys { key: 0, .. })) {
                self.hands.release_all();
            }
            return Ok(false);
        };
        self.blind = false;
        if let Some(view::Input::Touch(on)) = i {
            self.open()?;
            self.switch(on);
            return Ok(false);
        }
        // there is no pointer then, or not yet. Keys go on, and what is down can always come up
        let pointer = matches!(i, None | Some(view::Input::To(_) | view::Input::Buttons { .. } | view::Input::Wheel { .. }));
        let fingers = matches!(i, Some(view::Input::Fingers { .. }));
        if self.switching.is_some() && !matches!(i, Some(view::Input::LetGo)) || self.touch && pointer || !self.touch && fingers {
            return Ok(false);
        }
        if fingers && turns != 0 {
            // not known where they land
            self.hands.release_all();
            self.note = Some("Real touch works only while the picture is upright.".into());
            return Ok(false);
        }
        if self.turned.replace(turns) != Some(turns) {
            self.hands.set_rotation(turns);
        }
        let does = match &i {
            Some(view::Input::Buttons { down, .. }) => *down != 0,
            Some(view::Input::Keys { key, .. }) => *key != 0,
            Some(view::Input::Fingers { at, moved }) => !moved && at.iter().any(Option::is_some),
            Some(view::Input::Text(_) | view::Input::Do(_)) => true,
            _ => false,
        };
        if does {
            self.open()?;
        }
        self.u.note_input();
        let k = vision::point_scale(size.0, size.1) as f64;
        let r = match i {
            None => self.hands.live_wheel(self.at, 0.0, 0.0),
            Some(view::Input::To(p)) => {
                self.at = p;
                self.hands.live_to(p).map(|()| false)
            }
            // it turned under the finger: the place meant another one
            Some(view::Input::Buttons { down, wide, .. }) if down != 0 && wide != (size.0 > size.1) => Ok(false),
            Some(view::Input::Buttons { at, down, .. }) => {
                self.at = at;
                let first = if down == 0 { Ok(()) } else { self.settled() };
                first.and_then(|()| self.hands.live_buttons(at, down)).map(|()| false)
            }
            Some(view::Input::Wheel { at, dx, dy }) => {
                self.at = at;
                self.hands.live_wheel(at, dx * size.0 as f64 / k, dy * size.1 as f64 / k)
            }
            Some(view::Input::Keys { mods, key }) => self.hands.live_keys(mods, key).map(|()| false),
            Some(view::Input::Text(t)) => {
                // the keys that are down belong to what was typed before it
                let _ = self.hands.live_keys(0, 0);
                match self.hands.text(&t) {
                    // An agent tries these once and looks whether they came. Here the user looks, so nothing is taken for proven
                    Err(e) if e.code == Code::UntypableText && self.hands.characters() == phone::Characters::Taken => {
                        self.note = Some("Characters that a US keyboard doesn't have were sent another way. If they don't show, this iPhone doesn't take them.".into());
                        let of_a_key = |c: char| matches!(c, ' '..='~' | '\n' | '\t');
                        let all: Vec<char> = t.chars().collect();
                        let r = all.chunk_by(|a, b| of_a_key(*a) == of_a_key(*b)).try_for_each(|part| {
                            let s: String = part.iter().collect();
                            if of_a_key(part[0]) { self.hands.text(&s) } else { self.hands.try_unicode(&s) }
                        });
                        match r {
                            Err(e) if e.code == Code::UntypableText => {
                                self.note = Some(format!("Not all of it was typed: {}", e.detail));
                                Ok(false)
                            }
                            r => r.map(|()| false),
                        }
                    }
                    Err(e) if e.code == Code::UntypableText => {
                        self.note = Some(format!("Not typed: {}", e.detail));
                        Ok(false)
                    }
                    r => r.map(|()| false),
                }
            }
            Some(view::Input::Do(a)) => {
                let _ = self.hands.live_keys(0, 0);
                match a {
                    view::Act::Home => self.hands.home(),
                    view::Act::AppSwitcher => self.hands.app_switcher(),
                    view::Act::Spotlight => self.hands.spotlight(),
                }
                .map(|()| false)
            }
            Some(view::Input::Fingers { at, .. }) => self.hands.live_fingers(at).map(|()| false),
            Some(view::Input::LetGo | view::Input::Touch(_)) => {
                self.hands.release_all();
                Ok(false)
            }
        };
        match r {
            Ok(more) => Ok(more),
            // let go of from another thread, which says itself what comes of it
            Err(e) if e.code == Code::Cancelled && self.c.own.is_on() && !self.c.stopping.load(SeqCst) => Ok(false),
            Err(e) => Err(say(e)),
        }
    }

    fn note(&mut self) -> Option<String> {
        self.note.take()
    }

    fn touch(&self) -> Option<bool> {
        self.can_touch.then_some(self.touch)
    }

    fn letting_go(&self) -> Arc<dyn Fn() + Send + Sync> {
        let h = self.hands.clone();
        Arc::new(move || h.release_all())
    }

    fn beat(&mut self) -> std::result::Result<(), String> {
        if self.c.stopping.load(SeqCst) || self.c.retired.load(SeqCst) {
            return Err("iphone-mcp was stopped.".into());
        }
        if !self.c.paused.load(SeqCst) {
            return Err("`iphone-mcp resume` let the AI go on, so your control has ended.".into());
        }
        self.open()?;
        if let Some(e) = self.u.trust_refusal() {
            return Err(say(e));
        }
        if self.switched()? && !self.hands.ready() {
            return Err("The iPhone doesn't listen to this PC any more. Check Bluetooth on the iPhone.".into());
        }
        // hidden or black: nobody sees any more what a finger or a key does that is still down. A phone goes on deleting for as
        // long as Backspace is
        if lock(&self.c.own.shown).is_none() && !std::mem::replace(&mut self.blind, true) {
            self.hands.release_all();
        }
        // the page was heard a moment ago, or this would not be asked
        self.hands.live_on();
        // nobody else keeps it awake, as nobody has a lease. Not by `lets_sleep`, whose first question is whether control is
        // paused: here it always is, and a pause only for agents. What it asks further was asked above, but for a blocked app: the
        // user may use theirs
        if self.u.idle_for(self.c.cfg.nudge) {
            self.u.note_input();
            let _ = self.hands.nudge();
        }
        Ok(())
    }
}

impl Drop for Lane {
    fn drop(&mut self) {
        self.hands.release_all();
        self.u.let_go();
        self.c.nothing_is_known(&self.u);
        if self.touch || self.switching.is_some() || self.u.touches() {
            // The page hears at once that it is over. The phone's turn stays taken until it has its pointer again, or a batch would
            // begin without one. If it can't be done now, the housekeeper does it later
            let (c, u, hands) = (self.c.clone(), self.u.clone(), self.hands.clone());
            let give = move || {
                let r = u.touch_off().and_then(|()| u.listens(false, &*hands, u.cfg.pace.reconnect, &|| if c.stopping.load(SeqCst) { Err(Error::new(Code::Cancelled, "iphone-mcp ends")) } else { Ok(()) }));
                if let Err(e) = r {
                    tracing::warn!("after real touch: {}", e.detail);
                }
                u.turn_back();
            };
            // without a thread it waits here
            let give = Arc::new(Mutex::new(Some(give)));
            let run = { let g = give.clone(); move || { let f = lock(&g).take(); if let Some(f) = f { f() } } };
            if std::thread::Builder::new().name("touch back".into()).spawn(run).is_err() && let Some(f) = { let f = lock(&give).take(); f } {
                f();
            }
        } else {
            self.u.turn_back();
        }
        // the log says from when to when, and nothing of what was done
        self.c.write_down("you", "control the iPhone".into(), String::new(), "given back".into(), self.since.elapsed());
        self.c.own.times.fetch_add(1, SeqCst);
        self.c.own.on.store(false, SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every moment at which the user can come and go while a call runs.
    #[test]
    fn whatever_a_call_saw_of_the_users_time_stays_here() {
        let look = Call::Screen(Default::default());
        let begin = |o: &Own| {
            o.times.fetch_add(1, SeqCst);
            o.on.store(true, SeqCst);
        };
        let end = |o: &Own| {
            o.times.fetch_add(1, SeqCst);
            o.on.store(false, SeqCst);
        };
        let done = || Ok(Answer::default());
        let o = Own::default();
        let n = o.before(&look).unwrap();
        assert!(o.after(n, done()).is_ok(), "nobody came");
        let n = o.before(&look).unwrap();
        begin(&o);
        assert!(o.before(&look).is_err() && o.after(n, done()).is_err());
        end(&o);
        assert!(o.after(n, done()).is_err(), "came and went");
        // between the two marks of the beginning
        o.times.fetch_add(1, SeqCst);
        let n = o.before(&look).unwrap();
        o.on.store(true, SeqCst);
        assert!(o.after(n, done()).is_err());
        end(&o);
        assert!(o.after(n, done()).is_err());
        // what says nothing of the phone goes on
        begin(&o);
        let n = o.before(&Call::Phones(Default::default())).unwrap();
        assert!(o.after(n, done()).is_ok());
    }
}
