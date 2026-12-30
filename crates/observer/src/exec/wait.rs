//! Waiting for something on the screen, or for the phone, and checking it.

use super::*;
use crate::awake::Phone;

/// Between two looks for something that should be gone.
const APART: Duration = Duration::from_millis(300);
/// Between two questions to the phone itself.
const ASK: Duration = Duration::from_millis(500);

pub(super) const WAIT_FOR: Duration = Duration::from_millis(8000);

/// What `wait_for` waits for: all of it at once, or the first of `any`. One of `stop_on` ends it badly.
#[derive(Default)]
pub(super) struct Wish<'a> {
    pub(super) text: Option<&'a str>,
    pub(super) gone: Option<&'a str>,
    pub(super) image: Option<&'a str>,
    pub(super) stable: bool,
    pub(super) change: bool,
    pub(super) region: Option<Region>,
    pub(super) unlocked: bool,
    pub(super) notification: Option<&'a str>,
    pub(super) any: &'a [String],
    pub(super) stop_on: &'a [String],
}

impl Wish<'_> {
    /// Nothing of it is on the screen, which may be a locked one.
    fn only_the_phone(&self) -> bool {
        let screen = self.text.is_some() || self.gone.is_some() || self.image.is_some() || self.stable || self.change;
        !screen && self.any.is_empty() && self.stop_on.is_empty()
    }

    fn reads(&self) -> bool {
        self.text.is_some() || self.gone.is_some() || !self.any.is_empty() || !self.stop_on.is_empty()
    }
}

/// How a picture answers a [`Wish`].
#[derive(Default)]
struct Judged {
    /// All that was asked for is there, but for what takes time, such as coming to rest.
    ok: bool,
    seen: Vec<Seen>,
    bad: Vec<Seen>,
    /// Of `any`: all there are.
    which: Vec<usize>,
}

fn listed(v: &[Seen]) -> String {
    v.iter().map(|s| if s.says_more() { format!("'{}' in '{}'", s.text, s.line) } else { format!("'{}'", s.text) }).collect::<Vec<_>>().join(" and ")
}

impl Exec<'_> {
    /// Nothing of this picture is kept from us. Only then does it say something that a text isn't found on it.
    pub(super) fn sees_all(&mut self, f: &Frame) -> Result<bool> {
        self.hidden = if self.u.eyes.state() == VideoState::Black {
            Some("the picture is black, as the app hides its screen or the display is off")
        } else if !matches!(self.spotlight_part(f)?, Part::All) {
            Some("Spotlight is open or may be, and most of it isn't read, as it shows private things. `home` leaves it")
        } else if is_locked(&self.all_lines(f)?.clone(), f) && self.u.says_locked(Duration::ZERO) != Some(false) {
            Some("the phone is locked, and what is behind that can't be seen")
        } else {
            None
        };
        Ok(self.hidden.is_none())
    }

    /// The screen for a single look. Whether Spotlight came up is known only a while after the last input, and that is waited
    /// out.
    pub(super) fn whole_view(&mut self) -> Result<Frame> {
        let end = Instant::now() + self.pace.system + self.pace.launch * 2;
        loop {
            let f = self.visible()?;
            let known = !self.u.spotlight.load(Relaxed) || self.sent_at.is_none_or(|t| t.elapsed() > self.pace.system + self.pace.launch);
            if self.sees_all(&f)? || known || Instant::now() > end {
                return Ok(f);
            }
            self.pump(Duration::from_millis(50))?;
        }
    }

    /// Neither yes nor no. Never with a word of what is there.
    pub(super) fn untold(&self, what: &str) -> Error {
        let why = self.hidden.unwrap_or("not all of the screen can be seen");
        if self.sent {
            return Error::new(Code::NotConfirmed, format!("Whether {what} can't be told: {why}. Input was sent: look before you send it again"));
        }
        Error::new(Code::ProtectedScreen, format!("Whether {what} can't be told: {why}. Nothing was sent"))
    }

    /// Not on two pictures some time apart: one can be of a moment when nothing was drawn yet. False as well where it can't
    /// be told, and then `hidden` says why.
    pub(super) fn lacks(&mut self, text: &str, f: &Frame, region: Option<Region>) -> Result<bool> {
        if !self.sees_all(f)? || self.find_words(text, f, region)?.is_some() {
            return Ok(false);
        }
        self.wait(APART)?;
        let g = self.visible()?;
        Ok(self.sees_all(&g)? && self.find_words(text, &g, region)?.is_none())
    }

    pub(super) fn wait(&mut self, d: Duration) -> Result<()> {
        let end = Instant::now() + d;
        while Instant::now() < end {
            self.pump(end.saturating_duration_since(Instant::now()))?;
        }
        Ok(())
    }

    fn judge(&mut self, w: &Wish, f: &Frame, base: &Frame) -> Result<Judged> {
        let mut j = Judged::default();
        for t in w.stop_on {
            j.bad.extend(self.find_words(t, f, w.region)?);
        }
        for (i, t) in w.any.iter().enumerate() {
            if let Some(s) = self.find_proof(t, f, w.region, Some(base))? {
                j.seen.push(s);
                j.which.push(i);
            }
        }
        j.ok = w.any.is_empty() || !j.seen.is_empty();
        if let Some(t) = w.text {
            let s = self.find_proof(t, f, w.region, Some(base))?;
            j.ok &= s.is_some();
            j.seen.extend(s);
        }
        let area = w.region.map_or(Rect::new(0.0, 0.0, f32::MAX, f32::MAX), |r| self.map(f).native_rect(r));
        j.ok = j.ok
            && (!w.change || differs_in(Thumb::of(&**base), &**f, area, &self.path))
            && w.image.map_or(Ok(true), |i| self.image_hits(i, f, w.region).map(|v| !v.is_empty()))?
            && w.gone.map_or(Ok(true), |t| self.lacks(t, f, w.region))?
            // that none of these is there has to be seen as well
            && (w.stop_on.is_empty() || self.sees_all(f)?);
        Ok(j)
    }

    pub(super) fn wait_for(&mut self, w: Wish, most: Duration) -> Result<()> {
        if w.unlocked {
            return self.wait_for_the_user(most);
        }
        if w.only_the_phone() {
            return self.wait_for_the_phone(&w, most);
        }
        let base = match self.acted.as_ref() {
            Some((f, _)) => f.clone(),
            None => self.now()?,
        };
        // the screen of before the last input doesn't count, unless nothing comes of it
        let sent = self.acted.as_ref().map(|a| a.1);
        self.reaction()?;
        // a page can be slow to change, and what was there before is no answer. A while without any change is one
        let patience = Instant::now() + self.pace.system.min(most);
        let mut had: Vec<String> = Vec::new();
        if sent.is_some() {
            for t in w.text.into_iter().chain(w.any.iter().map(String::as_str)).chain(w.stop_on.iter().map(String::as_str)) {
                if self.find_words(t, &base, w.region)?.is_some() {
                    had.push(t.into());
                }
            }
        }
        let start = Instant::now();
        let end = self.until_when(start, most);
        let (mut looked, mut last_look) = (0, false);
        let mut j = Judged::default();
        // the picture since which the region has stood still
        let mut rest: Option<(Frame, Instant)> = None;
        loop {
            self.may_go_on()?;
            let f = self.now()?;
            if let (true, Some(r)) = (w.stable, w.region) {
                let area = self.map(&f).native_rect(r);
                if rest.as_ref().is_none_or(|(b, _)| b.id() != f.id() && differs_in(Thumb::of(&**b), &*f, area, &self.path)) {
                    rest = Some((f.clone(), f.at()));
                }
            }
            if f.id() != looked {
                looked = f.id();
                let t = Instant::now();
                j = self.judge(&w, &f, &base)?;
                if !j.ok && j.bad.is_empty() && w.reads() && is_locked(&self.lines(&f)?.clone(), &f) && self.u.says_locked(Duration::ZERO) != Some(false) {
                    return Err(crate::unit::locked());
                }
                self.breathe(start, t.elapsed())?;
                if self.hidden.is_some() {
                    // the same picture can be all there is to see a moment later
                    looked = 0;
                }
            }
            // a row that lights up under the finger is no new page
            let early = !had.is_empty() && Instant::now() < patience && share(&base, &f) < 0.1;
            let old = |v: &[Seen]| early && v.iter().any(|s| had.contains(&s.text));
            if !j.bad.is_empty() && !old(&j.bad) {
                return Err(self.stopped_on(&j, start));
            }
            let still = match &rest {
                Some((_, since)) => since.elapsed() >= self.pace.still,
                None => self.moved.elapsed() >= self.pace.still,
            };
            // `now` was up to date a moment ago, so a rest of this length is one
            if j.ok && !old(&j.seen) && (!w.stable || still && self.now()?.id() == looked) && self.phone_has(&w)? {
                let from = sent.unwrap_or(start);
                j.seen.iter().for_each(|s| self.came(s, from));
                if let (Some(s), [i, ..]) = (j.seen.first(), &j.which[..]) {
                    let more = if j.which.len() > 1 { format!(". All of these are there: {}", listed(&j.seen)) } else { String::new() };
                    self.notes.push(format!("Number {} of `any` came: '{}'{more}", i + 1, s.text));
                }
                return Ok(());
            }
            if last_look {
                break;
            }
            if Instant::now() >= end {
                last_look = true;
                continue;
            }
            let step = if w.stable { Duration::from_millis(10) } else { Duration::MAX };
            self.pump(end.saturating_duration_since(Instant::now()).min(step))?;
        }
        if (w.reads() || w.image.is_some())
            && let Some(f) = self.last.clone()
            && !self.sees_all(&f)?
        {
            return Err(self.untold("that came"));
        }
        let what = match (w.text, w.gone) {
            _ if !w.any.is_empty() => format!("None of {} appeared", w.any.iter().map(|t| format!("'{t}'")).collect::<Vec<_>>().join(", ")),
            (Some(t), _) => format!("'{t}' did not appear"),
            (_, Some(t)) => format!("'{t}' did not go away"),
            _ if w.image.is_some() => "The image did not appear".into(),
            _ if w.change => "Nothing changed".into(),
            _ => "The screen did not come to rest".into(),
        };
        let mut closest = Vec::new();
        for t in w.text.into_iter().chain(w.any.iter().map(String::as_str)) {
            closest.extend(self.closest_to(t));
        }
        Err(self.not_yet(&what, start, most).closest(pick::brief(closest)))
    }

    /// The end of a wait, which may be that of the call.
    fn until_when(&mut self, start: Instant, most: Duration) -> Instant {
        self.cut_off = start + most > self.last_moment();
        (start + most).min(self.last_moment())
    }

    /// Too late, or only too late for this call.
    fn not_yet(&mut self, what: &str, start: Instant, most: Duration) -> Error {
        let moving = if self.moved.elapsed() < ASK { ". The screen is still moving" } else { "" };
        let moving = format!("{moving}{}", self.only_in_banner());
        if self.cut_off {
            return Error::new(Code::WaitTimeout, format!("Not yet: {what} within {} s, and one call can't take longer{moving}. To go on waiting, send this `wait_for` again, and nothing before it", start.elapsed().as_secs()));
        }
        Error::new(Code::WaitTimeout, format!("{what} within {} ms{moving}", most.as_millis()))
    }

    fn stopped_on(&mut self, j: &Judged, start: Instant) -> Error {
        for s in &j.bad {
            self.came(s, start);
        }
        // it is in the error already
        self.notes.retain(|n| !n.contains("was found in"));
        let both = if j.seen.is_empty() { String::new() } else { format!(". There is also {}: which one counts can't be told", listed(&j.seen)) };
        Error::new(Code::StoppedOn, format!("{} came after {:.1} s{both}", listed(&j.bad), start.elapsed().as_secs_f32()))
    }

    // what the phone says without its screen

    /// Until the user has unlocked the phone, who may want it then: nothing of ours holds it on meanwhile or afterwards,
    /// and the batch ends here in any case.
    fn wait_for_the_user(&mut self, most: Duration) -> Result<()> {
        let start = Instant::now();
        let end = self.until_when(start, most);
        self.u.give_up(self.ask.client.id);
        self.u.byhand.forget();
        // a lit picture is the only sign that the display is on. None of it goes out
        self.u.wake()?;
        self.hands_off = true;
        let mut all_along = true;
        let r = loop {
            // the phone itself: what was known before can be older than the lock
            let now = self.u.awake.proven_on().0;
            if now == Phone::Open {
                break Ok(());
            }
            all_along = false;
            if self.u.awake.is_mute() {
                let e = self.u.no_word();
                if !e.retryable {
                    // over Wi-Fi alone it never says
                    break Err(e);
                }
            }
            if Instant::now() >= end {
                let what = if now == Phone::Unknown { "It could not be told whether the iPhone was unlocked" } else { "The iPhone was not unlocked" };
                break Err(self.not_yet(what, start, most).user("Unlock the iPhone, and say when that is done"));
            }
            let next = Instant::now() + ASK.min(end.saturating_duration_since(Instant::now()));
            let mut go = Ok(());
            while Instant::now() < next && go.is_ok() {
                go = self.check().and_then(|()| self.may_go_on());
                self.keep_going();
                std::thread::sleep(Duration::from_millis(20));
            }
            if go.is_err() {
                break go;
            }
        };
        self.hands_off = false;
        self.acted = None;
        r?;
        // also when it was open from the start: then the user unlocked it before this was asked, or never let go of it
        let so = if all_along { "unlocked already: it was not locked when this step began, so nothing was waited for" } else { "unlocked" };
        Err(Error::new(Code::Interrupted, format!("{so}. The user may be using the iPhone now, so nothing was sent and no picture was taken, and nothing keeps it awake. Once it is free, look with `screen` and send the rest as a new batch")))
    }

    /// An app sends something. Nothing is typed, pressed or read.
    fn wait_for_the_phone(&mut self, w: &Wish, most: Duration) -> Result<()> {
        let start = Instant::now();
        let end = self.until_when(start, most);
        let r = loop {
            match self.phone_has(w) {
                Ok(false) => {}
                r => break r,
            }
            if Instant::now() >= end {
                break Ok(false);
            }
            // a black or lost picture is nothing to stop for
            let until = Instant::now() + ASK.min(end.saturating_duration_since(Instant::now()));
            while Instant::now() < until {
                self.check()?;
                self.may_go_on()?;
                self.keep_going();
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        if r? {
            return Ok(());
        }
        let what = format!("No notification of '{}' was seen", w.notification.unwrap_or_default());
        let gap = if w.notification.is_some() && self.u.connection() != self.link { ". The link was down meanwhile, so one may have been missed: `notifications` lists what is there" } else { "" };
        let mut e = self.not_yet(&what, start, most);
        e.detail += gap;
        Err(e)
    }

    /// The parts of a wish that only the phone can answer.
    fn phone_has(&mut self, w: &Wish) -> Result<bool> {
        let Some(app) = w.notification else { return Ok(true) };
        let inbox = self.u.inbox()?;
        if inbox.arrived().is_some_and(|a| a.number < self.told) {
            // after a new connection they are counted anew, and an old number would never come
            self.told = 0;
            self.told_of.clear();
        }
        let mut since = self.told_of.get(app).copied().unwrap_or(self.told);
        let came = |since| match inbox.arrives(app, Some(since), Duration::ZERO, self.ask.cancelled) {
            Err(e) if e.code == Code::WaitTimeout => Ok(false),
            r => r.map(|()| true),
        };
        // one that came during the step before counts, also when it is gone again. None of them is read
        if !came(since)? {
            return Ok(false);
        }
        // the next wait is for the next one of this app: the newest number of all can be that of one still coming in
        let newest = inbox.arrived().map_or(since, |a| a.number);
        while since < newest && came(since)? {
            since += 1;
        }
        self.told_of.insert(app.to_owned(), since);
        self.notes.push(format!("A notification of {app} came: `notifications` has it"));
        Ok(true)
    }

    pub(super) fn wanted(&mut self, c: &Condition) -> Result<bool> {
        let f = self.whole_view()?;
        let holds = self.holds_all(c, &f, None)?.is_some();
        // left out by mistake would be as wrong as done by mistake
        if !holds && !self.sees_all(&f)? {
            return Err(self.untold("the `if` of this step holds"));
        }
        self.wanted_on = holds.then_some(f);
        Ok(holds)
    }

    /// What `assert` finds. Err: it can't be told.
    pub(super) fn check_now(&mut self, a: &Do) -> Result<std::result::Result<Vec<Seen>, String>> {
        let Do::Assert { text, gone, image, region, any, .. } = a else { return Ok(Ok(Vec::new())) };
        let f = self.whole_view()?;
        let mut seen = Vec::new();
        if let Some(t) = text {
            match self.find_proof(t, &f, *region, None)? {
                Some(s) => seen.push(s),
                None if self.banner.is_some() => return Err(self.unclear()),
                None if !self.sees_all(&f)? => return Err(self.untold("this holds")),
                None => return Ok(Err(format!("'{t}' is not on the screen"))),
            }
        }
        if !any.is_empty() {
            let mut hits = Vec::new();
            for t in any {
                hits.extend(self.find_proof(t, &f, *region, None)?);
            }
            if hits.is_empty() && self.banner.is_some() {
                return Err(self.unclear());
            }
            if hits.is_empty() && !self.sees_all(&f)? {
                return Err(self.untold("this holds"));
            }
            if hits.is_empty() {
                return Ok(Err(format!("None of {} is on the screen", any.iter().map(|t| format!("'{t}'")).collect::<Vec<_>>().join(", "))));
            }
            seen.extend(hits);
        }
        if let Some(t) = gone
            && !self.lacks(t, &f, *region)?
        {
            if self.hidden.is_some() {
                return Err(self.untold("this holds"));
            }
            return Ok(Err(format!("'{t}' is on the screen")));
        }
        if let Some(i) = image
            && self.image_hits(i, &f, *region)?.is_empty()
        {
            if !self.sees_all(&f)? {
                return Err(self.untold("this holds"));
            }
            return Ok(Err("The image is not on the screen".into()));
        }
        Ok(Ok(seen))
    }

    /// Neither yes nor no.
    fn unclear(&self) -> Error {
        Error::new(Code::NotConfirmed, format!("This can't be told{}. Nothing was sent: look, or wait until it is gone", self.only_in_banner()))
    }

    pub(super) fn assert(&mut self, a: &Do) -> Result<()> {
        let Do::Assert { text, gone, image, any, soft, .. } = a else { return Ok(()) };
        let r = self.check_now(a);
        let closest = match (&r, text) {
            (Ok(Err(_)), Some(t)) => self.closest_to(t),
            _ => Vec::new(),
        };
        if !*soft {
            return match r? {
                Ok(seen) => {
                    self.notes.extend(seen.iter().filter(|s| s.says_more()).map(|s| format!("'{}' was found in '{}'", s.text, s.line)));
                    Ok(())
                }
                Err(why) => Err(Error::new(Code::AssertFailed, why).closest(closest)),
            };
        }
        let what = [text.as_ref().map(|t| format!("'{t}'")), (!any.is_empty()).then(|| format!("one of {any:?}")), gone.as_ref().map(|t| format!("'{t}' gone")), image.as_ref().map(|_| "the image".into())];
        let what = what.into_iter().flatten().collect::<Vec<String>>().join(" and ");
        let mut c = Checked { index: self.step, what, ok: None, line: None, at: None, after_ms: None };
        match r {
            Ok(Ok(seen)) => {
                let map = self.last.clone().map(|f| self.map(&f));
                (c.ok, c.line) = (Some(true), seen.first().map(|s| s.line.clone()));
                c.at = seen.first().zip(map).map(|(s, m)| m.shown(s.at));
            }
            Ok(Err(_)) => (c.ok, c.line) = (Some(false), closest.into_iter().next()),
            // a screen that can't be seen says neither yes nor no
            Err(e) if matches!(e.code, Code::ProtectedScreen | Code::Internal | Code::NotConfirmed) => c.line = self.banner.as_ref().map(|s| s.line.clone()),
            Err(e) => return Err(e),
        }
        self.checks.push(c);
        Ok(())
    }
}
