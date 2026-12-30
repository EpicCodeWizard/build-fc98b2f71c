//! What the live page may show. The same as an agent may see, and in doubt less: with Spotlight open an agent gets the upper
//! part of its own search, and the page gets nothing. What the user opens by hand and what they have blocked is hidden, too.
//!
//! While somebody looks at the page it may start the pictures, once the phone says that it is unlocked. It sends no input and
//! switches no driver, and it ends the capture that it started, unless an agent has used the phone since.

use std::sync::Arc;
use std::sync::atomic::Ordering::{Relaxed, SeqCst};
use std::time::{Duration, Instant};

use phone::VideoState;
use proto::PhoneState;
use view::{Hidden, Look, Shown, State};
use vision::Encoder;

use crate::awake::Phone;
use crate::byhand::Judged;
use crate::searching::Part;
use crate::unit::{ASKED, Unit};
use crate::{Core, Observer, lock};

/// Longest edge, enough for a small window on a sharp display.
const EDGE: u32 = 1000;
const QUALITY: u8 = 72;
/// A screen that stands still is asked about its lock this often.
const ASK: Duration = Duration::from_secs(1);
/// While a one-time code may be on the screen, each picture has to be read first, which is much work.
const READ: Duration = Duration::from_secs(1);

/// Between two tries to start the pictures.
const AGAIN: Duration = Duration::from_secs(5);

/// No client: nothing of a search was typed by the page.
const NOBODY: u64 = u64::MAX;

#[derive(Default)]
pub struct Page {
    /// The phone it shows.
    udid: String,
    tried: Option<Instant>,
    /// The phone whose capture was started for the page, as long as no agent uses it.
    began: Option<String>,
    encoder: Encoder,
    asked: Option<Instant>,
    /// When the last picture was read for a code.
    read: Option<Instant>,
    /// Of the last picture, and how it was turned.
    size: Option<(u32, u32)>,
    turns: u8,
    /// What it has made out of the user's own hand on the phone.
    judged: Judged,
    /// The phone was not open at the last look.
    shut: bool,
}

impl Unit {
    /// Nothing of the screen may be shown, as far as our own actions tell. Asks nobody.
    fn passing_private(&self) -> bool {
        self.may_show_unlocked().is_err() || self.spotlight.load(SeqCst)
    }

    /// The same for the activity log, on a phone that is locked as well.
    pub(crate) fn passes_private(&self) -> bool {
        self.passing_private() || self.awake.is_off()
    }

    /// `barred`: whether a blocked app is in front.
    fn page_hides(&self, barred: &dyn Fn() -> bool) -> Option<Hidden> {
        if self.passing_private() || self.byhand.is_on() || barred() {
            return Some(Hidden::Private);
        }
        match self.awake.now() {
            Phone::Open if self.passing_private() => Some(Hidden::Private),
            Phone::Open => None,
            Phone::Off => Some(Hidden::Locked),
            Phone::Unknown => Some(Hidden::Unsure),
        }
    }

    fn page(&self, p: &mut Page, after: u64, wait: Duration, barred: &dyn Fn() -> bool) -> Result<Option<Shown>, Hidden> {
        match self.eyes.state() {
            VideoState::Stopped => return Err(Hidden::Off),
            VideoState::Starting => return Err(Hidden::Starting),
            VideoState::Lost | VideoState::NoSignal => return Err(Hidden::Lost),
            // to ask it can take 2 s, and the picture from before must not stand there meanwhile
            VideoState::Black | VideoState::Live if self.awake.is_off() && !std::mem::replace(&mut p.shut, true) => return Err(Hidden::Unsure),
            // a lock ends in black as well
            VideoState::Black => return Err(self.page_hides(barred).unwrap_or(Hidden::Black)),
            VideoState::Live => {}
        }
        p.shut = self.awake.is_off();
        // it can come to the front, or be known to, while the picture stands still
        if self.passing_private() || self.byhand.is_on() || barred() {
            return Err(Hidden::Private);
        }
        let coded = self.code.any();
        if coded && let Some(left) = p.read.and_then(|t| READ.checked_sub(t.elapsed())) {
            std::thread::sleep(left.min(wait));
            if left > wait {
                return self.page_hides(barred).map_or(Ok(None), Err);
            }
        }
        self.look_turn(ASKED);
        let f = if after == 0 { self.eyes.latest() } else { self.eyes.newer(after, wait) };
        let Some(f) = f else {
            if self.eyes.state() != VideoState::Live {
                return Err(Hidden::Lost);
            }
            if after == 0 {
                return Err(Hidden::Starting);
            }
            if p.asked.is_some_and(|t| t.elapsed() < ASK) {
                return if self.passing_private() { Err(Hidden::Private) } else { Ok(None) };
            }
            p.asked = Some(Instant::now());
            return self.page_hides(barred).map_or(Ok(None), Err);
        };
        // it was locked when somebody last asked, and only asking again tells that it is open
        if self.awake.is_off() && let Some(h) = self.page_hides(barred) {
            return Err(h);
        }
        // from before it was unlocked: the first one after that is on its way, or this one shows after all
        let f = self.since_open(self.by_now(f), &|| false).map_err(|_| Hidden::Locked)?;
        let open = self.awake.was_open(f.at());
        // the gate of the agent's views. Whoever makes it stricter does so for the page, too
        if !matches!(self.spotlight_part(&f, NOBODY, false), Ok(Part::All)) {
            return Err(Hidden::Private);
        }
        if self.seems_by_hand(&f, &mut p.judged, true) {
            return Err(Hidden::Private);
        }
        let id = f.id();
        if coded {
            p.read = Some(Instant::now());
        }
        // what can't be read can't be painted over
        let f = self.presentable(f).map_err(|_| Hidden::Private)?;
        let made = p.encoder.image(&f.planes(), EDGE, QUALITY).map_err(|_| Hidden::Lost)?;
        // asked after the picture was taken: only then its answer is about this picture
        p.asked = Some(Instant::now());
        match self.page_hides(barred) {
            Some(h) => Err(h),
            // it was locked for a moment while this was made
            None if open && !self.awake.was_open(f.at()) => Err(Hidden::Locked),
            None if self.eyes.state() == VideoState::Black => Err(Hidden::Black),
            // a code was typed while this was made
            None if !coded && self.code.any() => Ok(None),
            None => Ok(Some(Shown { id, width: made.width, height: made.height, jpeg: made.data.into() })),
        }
    }
}

impl Unit {
    /// For the user who has control. It is their own phone: what an agent may not see is left out only where they can't use it
    /// either, on a locked phone.
    fn yours(&self, p: &mut Page, after: u64, wait: Duration) -> Result<Option<Shown>, Hidden> {
        match self.eyes.state() {
            VideoState::Stopped => return Err(Hidden::Off),
            VideoState::Starting => return Err(Hidden::Starting),
            VideoState::Lost | VideoState::NoSignal => return Err(Hidden::Lost),
            VideoState::Black | VideoState::Live => {}
        }
        // `Lane::beat` asks the phone. What by-hand and the blocked apps hide from others is what the user works with here
        if self.awake.is_off() {
            return Err(Hidden::Locked);
        }
        if self.eyes.state() == VideoState::Black {
            return Err(Hidden::Black);
        }
        self.look_turn(ASKED);
        let f = if after == 0 { self.eyes.latest() } else { self.eyes.newer(after, wait) };
        let Some(f) = f else { return if after == 0 { Err(Hidden::Starting) } else { Ok(None) } };
        if !self.awake.was_open(f.at()) {
            return Ok(None);
        }
        // iOS can ask to trust this PC as capture starts, and that is found by reading
        if p.read.is_none_or(|t| t.elapsed() >= READ * 2) {
            p.read = Some(Instant::now());
            let _ = self.read(&f);
        }
        let made = p.encoder.image(&f.planes(), EDGE, QUALITY).map_err(|_| Hidden::Lost)?;
        if self.awake.is_off() {
            return Err(Hidden::Locked);
        }
        let size = { let p = f.planes(); (p.width, p.height) };
        let other = p.size.replace(size) != Some(size);
        if other || f.turned() != 0 {
            p.turns = self.turns(&f);
            // where a press arrives hangs on it
            let _ = self.lying(&f);
        }
        if other {
            self.host.fit(&self.udid, size.0, size.1);
        }
        Ok(Some(Shown { id: f.id(), width: made.width, height: made.height, jpeg: made.data.into() }))
    }
}

impl Core {
    /// The phone somebody has, or the only one that sends pictures.
    pub(crate) fn on_page(&self) -> Option<Arc<Unit>> {
        let mut all: Vec<_> = lock(&self.units).values().cloned().collect();
        all.sort_by(|a, b| a.udid.cmp(&b.udid));
        let held = all.iter().find(|u| u.controlled_by().is_some());
        held.or_else(|| all.iter().find(|u| u.eyes.state() != VideoState::Stopped)).cloned()
    }

    pub(crate) fn page_state(&self) -> State {
        if self.stopping.load(Relaxed) || self.finishing.load(Relaxed) || self.retired.load(Relaxed) {
            State::Stopped
        } else if self.own.is_on() {
            State::Yours
        } else if self.paused.load(Relaxed) {
            State::Paused
        } else if lock(&self.units).values().any(|u| u.in_call() && u.controlled_by().is_some()) {
            State::Working
        } else {
            State::Ready
        }
    }
}

impl Core {
    /// The only phone whose pictures need nothing but a start.
    pub(crate) fn at_rest(&self) -> Option<Arc<Unit>> {
        let ready: Vec<_> = lock(&self.status).iter().filter(|p| p.state >= PhoneState::DriverReady).map(|p| p.id.clone()).collect();
        match &ready[..] {
            [one] => Some(self.unit(one)),
            _ => None,
        }
    }

    /// Starts the pictures for the page, on a thread of its own, as a stuck phone takes long to answer.
    fn begin(self: &Arc<Self>, p: &mut Page, u: &Arc<Unit>) -> Hidden {
        if self.page_state() != State::Ready || u.keep_apple.load(Relaxed) {
            return Hidden::Off;
        }
        if p.tried.is_some_and(|t| t.elapsed() < AGAIN) {
            return if p.began.is_some() { Hidden::Starting } else { Hidden::Off };
        }
        p.tried = Some(Instant::now());
        match u.awake.may_start() {
            Phone::Open => {}
            Phone::Off => return Hidden::Locked,
            Phone::Unknown => return Hidden::Unsure,
        }
        let (c, u2) = (self.clone(), u.clone());
        let run = move || {
            // the page may be gone again, and the user may have said stop
            if c.watched.load(SeqCst) && c.page_state() == State::Ready {
                let _ = pipe::guarded(|| u2.wake());
            }
            if !c.watched.load(SeqCst) {
                c.end_for_page(&u2);
            }
        };
        if std::thread::Builder::new().name("view starts".into()).spawn(run).is_err() {
            return Hidden::Off;
        }
        p.began = Some(u.udid.clone());
        Hidden::Starting
    }

    /// Whoever uses the phone keeps its pictures.
    fn end_for_page(&self, u: &Unit) {
        let Some(_turn) = u.try_turn() else { return };
        if u.controlled_by().is_none() && u.eyes.recording().is_none() && !self.watched.load(SeqCst) {
            u.eyes.stop();
        }
    }
}

impl view::Source for Observer {
    fn watched(&self, on: bool) {
        self.0.watched.store(on, SeqCst);
        if !on {
            // the log was read for the page, unless an agent has the phone
            lock(&self.0.units).values().filter(|u| u.controlled_by().is_none()).for_each(|u| u.front.stop());
        }
        let mut p = lock(&self.0.page);
        p.tried = None;
        if let Some(id) = p.began.take_if(|_| !on) {
            let c = self.0.clone();
            // ending it may hang on a stuck phone
            let _ = std::thread::Builder::new().name("view ends".into()).spawn(move || c.end_for_page(&c.unit(&id)));
        }
    }

    fn look(&self, after: u64, wait: Duration) -> Look {
        let c = &self.0;
        let u = c.on_page().or_else(|| c.at_rest());
        let r = match (c.page_state(), &u) {
            (State::Stopped, _) | (_, None) => Err(Hidden::Off),
            (_, Some(u)) => {
                let mut p = lock(&c.page);
                // ids grow across the phones of one PC, but another phone's picture is news even if it is older
                let other = std::mem::replace(&mut p.udid, u.udid.clone()) != u.udid;
                if other {
                    p.judged = Default::default();
                }
                if u.controlled_by().is_some() {
                    // from here on it is the agent's
                    p.began = None;
                }
                if c.cfg.blocked.in_force() && !c.own.is_on() {
                    // only the phone's log names the app in front, and without an agent nobody else has it opened
                    u.front.start(Some(u.clone()));
                }
                match u.eyes.state() {
                    VideoState::Stopped => Err(c.begin(&mut p, u)),
                    _ => u.page(&mut p, if other { 0 } else { after }, wait, &|| c.barred_app(u.holder().unwrap_or(NOBODY), u).is_err()),
                }
            }
        };
        let (hidden, picture) = match r {
            Ok(p) => (None, p),
            Err(h) => (Some(h), None),
        };
        // the last word: the user may have stopped it while this was made
        let state = c.page_state();
        let gone = state == State::Stopped;
        Look { state, client: u.and_then(|u| u.controlled_by()), hidden: if gone { Some(Hidden::Off) } else { hidden }, picture: picture.filter(|_| !gone), questions: c.approvals.list() }
    }

    fn phones(&self) -> Vec<(String, String)> {
        self.0.to_take()
    }

    fn take(&self, which: Option<&str>) -> std::result::Result<Box<dyn view::Hands>, String> {
        self.0.take(which)
    }

    fn look_yours(&self, after: u64, wait: Duration) -> Look {
        let c = &self.0;
        let theirs = lock(&c.own.phone).clone().map(|id| c.unit(&id));
        let r = match theirs {
            Some(u) if c.own.is_on() => {
                let mut p = lock(&c.yours);
                let r = u.yours(&mut p, after, wait);
                // where nothing shows, nothing can be meant
                match &r {
                    Ok(Some(_)) => *lock(&c.own.shown) = p.size.map(|s| (s, p.turns)),
                    Ok(None) => {}
                    Err(_) => *lock(&c.own.shown) = None,
                }
                r
            }
            _ => Err(Hidden::Off),
        };
        let (hidden, picture) = match r {
            Ok(p) => (None, p),
            Err(h) => (Some(h), None),
        };
        Look { state: c.page_state(), hidden, picture: picture.filter(|_| c.own.is_on()), ..Look::default() }
    }

    fn activity(&self) -> Arc<view::Log> {
        self.0.log.clone()
    }
}
