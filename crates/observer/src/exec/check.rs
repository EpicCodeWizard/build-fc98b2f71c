//! Proof: whether something holds on the screen, that an action led to it, and repeating an action until it does.

use super::*;
use crate::banner::{self, News};

/// How long `expect` waits, unless the step has a `timeout_ms`.
const PROVE: Duration = Duration::from_millis(8000);
/// So often `until` repeats, unless the step has a `max`.
const REPEAT: u32 = 10;
/// Long enough to see a clock with seconds move.
const WATCH: Duration = Duration::from_millis(1100);
/// Longer than a slow spinner takes for one step.
const REST: Duration = Duration::from_millis(200);
/// Smaller changes are no proof: a digit of the clock. Nor is anything as thin as a caret. In points.
const TELLS: f32 = 20.0;
const CARET: f32 = 10.0;
/// Lines of a paragraph that a phrase may run over.
const WRAPS: usize = 4;

/// A text that was found, in native pixels.
#[derive(Clone, Debug)]
pub(super) struct Seen {
    pub(super) text: String,
    /// All of the line, cut at 80 characters: "Not delivered" has "delivered" in it, and only the agent can tell.
    pub(super) line: String,
    pub(super) at: Rect,
    /// When the picture came that showed it first.
    pub(super) since: Instant,
}

impl Seen {
    /// The line says more than what was asked for.
    pub(super) fn says_more(&self) -> bool {
        !self.line.trim().eq_ignore_ascii_case(self.text.trim())
    }
}

/// Chinese, Japanese, Thai and the like have no spaces, so a word can't be told from a part of one.
fn unspaced(s: &str) -> bool {
    s.chars().any(|c| matches!(c as u32, 0x0E00..=0x0EFF | 0x1000..=0x109F | 0x1780..=0x17FF | 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x3FFFF))
}

/// Lines under each other that belong together, joined, the first of them at `i`.
fn paragraph(lines: &[TextLine], i: usize) -> Option<TextLine> {
    let below = |a: &TextLine| {
        let p = a.bounds;
        let next = |b: &&TextLine| {
            let q = b.bounds;
            q.y > p.center().1 && q.y - p.bottom() < p.h && p.x.max(q.x) < p.right().min(q.right()) && (p.h - q.h).abs() < 0.5 * p.h
        };
        lines.iter().filter(next).min_by(|a, b| a.bounds.y.total_cmp(&b.bounds.y))
    };
    let mut all = vec![lines.get(i)?];
    while all.len() < WRAPS
        && let Some(n) = below(all[all.len() - 1])
    {
        all.push(n);
    }
    let words = if all.iter().any(|l| l.words.is_empty()) { Vec::new() } else { all.iter().flat_map(|l| l.words.clone()).collect() };
    (all.len() > 1).then(|| TextLine {
        text: all.iter().map(|l| l.text.trim()).collect::<Vec<_>>().join(" "),
        bounds: all.iter().fold(Rect::default(), |r, l| r.union(&l.bounds)),
        confidence: all.iter().map(|l| l.confidence).fold(1.0, f32::min),
        words,
    })
}

/// Where `text` stands as whole words, best first: "Saved" is no "Save", and "Connected" no part of "Disconnected". The
/// lines, and the places of the words.
pub(super) fn whole_words(lines: &[TextLine], text: &str, region: Option<Rect>) -> Vec<(String, Rect)> {
    let (matching, least) = if unspaced(text) { (TextMatch::Contains, 0.8) } else { (TextMatch::Best, 0.9) };
    let q = TextQuery { region, matching, ..TextQuery::from(text) };
    let hits = |l: &[TextLine]| vision::find_all(l, &q).into_iter().filter(|m| m.score > least).map(|m| (m.line, m.bounds)).collect::<Vec<_>>();
    let v = hits(lines);
    if !v.is_empty() || !unspaced(text) && text.split_whitespace().nth(1).is_none() {
        return v;
    }
    let mut v: Vec<(String, Rect)> = Vec::new();
    for hit in (0..lines.len()).filter_map(|i| paragraph(lines, i)).flat_map(|p| hits(&[p])) {
        // the same words again, from a paragraph that begins a line later
        if !v.iter().any(|o| o.1.iou(&hit.1) > 0.3) {
            v.push(hit);
        }
    }
    v
}

/// The change lies where something was moving before.
fn is_own(r: &Rect, own: &[Rect], pt: f32) -> bool {
    own.iter().any(|o| o.grow(12.0 * pt).intersect(r).area() >= 0.6 * r.area())
}

/// What the agent called the thing, for messages: never what was typed.
pub(super) fn called(a: &Do) -> String {
    let on = |t: &Target| t.text.as_ref().map(|t| format!(" on '{}'", t.chars().take(40).collect::<String>())).unwrap_or_default();
    let more = match a {
        Do::Tap { target, .. } | Do::DoubleTap { target } | Do::LongPress { target, .. } | Do::Press { target } | Do::Move { target, .. } => on(target),
        Do::Reveal { target, .. } | Do::Choose { target, .. } | Do::Pick { target, .. } | Do::SetSwitch { target, .. } | Do::SetSlider { target, .. } => on(target),
        Do::Drag { from, .. } | Do::Swipe { from: Some(from), .. } => on(from),
        Do::OpenApp { name, .. } | Do::CloseApp { name } => format!(" '{name}'"),
        Do::Answer { text, .. } => format!(" '{text}'"),
        _ => String::new(),
    };
    format!("`{}`{more}", plan::name(a))
}

/// What it asks for, in a few words.
fn asked(c: &Condition) -> String {
    let parts = [
        c.text.as_ref().map(|t| format!("'{t}'")),
        c.gone.as_ref().map(|t| format!("'{t}' gone")),
        c.change.then(|| "a change".to_owned()),
    ];
    parts.into_iter().flatten().collect::<Vec<_>>().join(" and ")
}

impl Exec<'_> {
    fn hits(&mut self, text: &str, f: &Frame, region: Option<Region>) -> Result<Vec<(String, Rect)>> {
        let lines = self.lines(f)?;
        Ok(whole_words(&lines, text, region.map(|r| self.map(f).native_rect(r))))
    }

    fn seen(&self, text: &str, f: &Frame, (line, at): (String, Rect)) -> Seen {
        Seen { text: text.into(), line: line.chars().take(80).collect(), at, since: self.first_shown(f, at) }
    }

    /// The text as whole words on this picture, whoever shows it.
    pub(super) fn find_words(&mut self, text: &str, f: &Frame, region: Option<Region>) -> Result<Option<Seen>> {
        Ok(self.hits(text, f, region)?.into_iter().next().map(|h| self.seen(text, f, h)))
    }

    /// The same as proof, so not in a notification. `base`: the screen from before the step.
    pub(super) fn find_proof(&mut self, text: &str, f: &Frame, region: Option<Region>, base: Option<&Frame>) -> Result<Option<Seen>> {
        let hits = self.hits(text, f, region)?;
        if hits.is_empty() {
            return Ok(None);
        }
        let lines = self.lines(f)?;
        let news = self.news();
        // a banner can stay until somebody swipes it away. What was one before the step still is, whatever page lies under it
        let mut before = Vec::new();
        let base = match base {
            Some(b) => {
                let (old, was) = (self.hits(text, b, region)?, self.lines(b)?);
                before.extend(old.iter().map(|h| h.1).filter(|r| banner::may_be(*r, &was, b, None, &self.path, news)));
                // text that stood there before came with no banner since, and then only its looks tell
                old.is_empty().then_some(b)
            }
            None => None,
        };
        let is_page = |at: Rect| !banner::may_be(at, &lines, f, base, &self.path, news) && !before.iter().any(|r| r.iou(&at) > 0.5);
        let (page, over): (Vec<_>, Vec<_>) = hits.into_iter().partition(|h| is_page(h.1));
        if let Some(h) = page.into_iter().next() {
            return Ok(Some(self.seen(text, f, h)));
        }
        self.banner = over.into_iter().next().map(|h| self.seen(text, f, h));
        Ok(None)
    }

    /// What the phone tells about notifications: whether one came since the call began, or so shortly before that its banner
    /// can still be up. Which app it was, and what it says, is nobody's business here.
    fn news(&self) -> News {
        match (self.known, self.u.arrived()) {
            // the phone tells of one that came while the link was down as of an old one
            (Some(_), _) if self.u.connection() != self.link => News::Came,
            // a lower number is one of a new connection
            (Some(k), Some(a)) if a.number != k || a.ago.is_some_and(|t| t < banner::UP) => News::Came,
            (Some(_), Some(_)) => News::None,
            // it told before: one is coming in, or the link is gone
            (Some(_), None) => News::Came,
            _ => News::Unknown,
        }
    }

    /// For a wait that ended without its proof.
    pub(super) fn only_in_banner(&self) -> String {
        let Some(s) = &self.banner else { return String::new() };
        let at = self.last.as_ref().map_or([0.0; 4], |f| self.map(f).shown(s.at));
        format!(". '{}' was only seen at the top, in what may be a notification and not the page: '{}' at [{}, {}, {}, {}]", s.text, s.line, at[0], at[1], at[2], at[3])
    }

    /// Reading is slower than the pictures: the first of the last few that looks the same there.
    fn first_shown(&self, f: &Frame, at: Rect) -> Instant {
        let mut first = f.clone();
        while let Some(p) = first.id().checked_sub(1).and_then(|id| self.u.eyes.recent(id))
            && !differs_in(Thumb::of(&*p), &**f, at, &self.path)
        {
            first = p;
        }
        first.at()
    }

    /// What it was closest to, for an error.
    pub(super) fn closest_to(&mut self, text: &str) -> Vec<String> {
        let Some(f) = self.last.clone() else { return Vec::new() };
        let Ok(lines) = self.lines(&f) else { return Vec::new() };
        match vision::find(&lines, &TextQuery::from(text)) {
            Found::None { closest } => pick::brief(closest),
            Found::One(m) => pick::brief(vec![m.line]),
            Found::Ambiguous(v) => pick::brief(v.into_iter().map(|m| m.line).collect()),
        }
    }

    /// Notes what was found: for a result of its own, and in words where the line says more than was asked.
    pub(super) fn came(&mut self, s: &Seen, from: Instant) {
        let at = self.last.clone().map(|f| self.map(&f).shown(s.at));
        let after = s.since.saturating_duration_since(from);
        if s.says_more() {
            self.notes.push(format!("'{}' was found in '{}'", s.text, s.line));
        }
        self.checks.push(Checked { index: self.step, what: s.text.clone(), ok: Some(true), line: Some(s.line.clone()), at, after_ms: Some(after.as_millis() as u64) });
    }

    /// Something changed since `base` that is more than the thing touched lighting up. In a region of the agent's choice
    /// anything but our pointer counts.
    fn changed_since(&self, base: &Frame, f: &Frame, region: Option<Region>) -> bool {
        let Some(v) = changes(Thumb::of(&**base), &**f, &self.path) else { return true };
        if let Some(r) = region {
            let area = self.map(f).native_rect(r);
            return v.iter().any(|b| !b.intersect(&area).is_empty());
        }
        let pt = vision::point_scale(size_of(f).0, size_of(f).1);
        v.iter().any(|r| r.w > CARET * pt && r.w.max(r.h) >= TELLS * pt && !self.is_touched(r, f))
    }

    /// The change since `base` is there to stay. A spinner, a clock or a video was moving before, and goes on. For a while:
    /// a small thing is watched for more than a second, as a clock changes that often.
    fn stays(&mut self, base: &Frame, f: &Frame) -> Result<bool> {
        let Some(v) = changes(Thumb::of(&**base), &**f, &self.path) else { return Ok(true) };
        let (w, h) = size_of(f);
        let share = v.iter().map(Rect::area).sum::<f32>() / (w * h) as f32;
        let end = Instant::now() + if share < 0.1 { WATCH } else { Duration::from_millis(300) };
        while Instant::now() < end {
            self.pump(Duration::from_millis(50))?;
            let g = self.now()?;
            if v.iter().any(|r| differs_in(Thumb::of(&**f), &*g, *r, &self.path)) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Everything that moves by itself now, watched for long enough to see a clock.
    fn movers(&mut self) -> Result<Vec<Rect>> {
        let mut all: Vec<Rect> = Vec::new();
        let (mut last, end) = (self.now()?, Instant::now() + WATCH);
        while Instant::now() < end {
            self.pump(Duration::from_millis(50))?;
            let f = self.now()?;
            if f.id() != last.id() {
                for r in changes(Thumb::of(&*last), &*f, &self.path).unwrap_or_else(|| vec![Rect::new(0.0, 0.0, f32::MAX, f32::MAX)]) {
                    match all.iter_mut().find(|a| !a.intersect(&r).is_empty()) {
                        Some(a) => *a = a.union(&r),
                        None => all.push(r),
                    }
                }
                last = f;
            }
        }
        Ok(all)
    }

    /// All of `c` holds on this picture. Some: with what was found, which can be nothing. `base` is what `change` compares with.
    pub(super) fn holds_all(&mut self, c: &Condition, f: &Frame, base: Option<&Frame>) -> Result<Option<Vec<Seen>>> {
        if c.app.is_some() {
            return Err(Error::not_built("`app` as a condition"));
        }
        if c.change && !base.is_some_and(|b| self.changed_since(b, f, c.region)) {
            return Ok(None);
        }
        let mut seen = Vec::new();
        if let Some(t) = &c.text {
            match self.find_proof(t, f, c.region, base)? {
                Some(s) => seen.push(s),
                None => return Ok(None),
            }
        }
        // the slow one last
        if let Some(t) = &c.gone
            && !self.lacks(t, f, c.region)?
        {
            return Ok(None);
        }
        Ok(Some(seen))
    }

    /// Before the first input of a step with `expect`: what holds already proves nothing, so then nothing is sent.
    pub(super) fn look_first(&mut self) -> Result<()> {
        if self.guard.is_none() {
            return Ok(());
        }
        let c = self.guard.take().expect("just seen");
        let f = if c.gone.is_some() { self.whole_view()? } else { self.visible()? };
        if self.holds_all(&c, &f, None)?.is_some() {
            let what = match (&c.text, &c.gone) {
                (Some(t), None) => format!("'{t}' is on the screen already"),
                (None, Some(t)) => format!("'{t}' is not on the screen now"),
                _ => "What is expected is true already".into(),
            };
            let e = format!("{what}, so it can't show that this worked. Nothing was sent. Expect something that only comes by it, or `change: true`");
            return Err(Error::new(Code::AlreadyThere, e));
        }
        if c.gone.is_some() && !self.sees_all(&f)? {
            return Err(self.untold("what should go is there now"));
        }
        self.proof_base = Some(self.now()?);
        Ok(())
    }

    /// Runs the step once, and waits for its proof. It is never sent again.
    pub(super) fn run_proved(&mut self, a: &Action, c: &Condition) -> Result<()> {
        let most = a.timeout_ms.map_or(PROVE, Duration::from_millis);
        self.proof_base = Some(self.now()?);
        // an app that is open already may show the text already, which is as good
        self.guard = (!matches!(a.what, Do::OpenApp { .. })).then(|| c.clone());
        let r = self.run_for_proof(a);
        self.guard = None;
        r?;
        let from = self.sent_at.unwrap_or_else(Instant::now);
        let what = called(&a.what);
        match self.prove(c, from, most) {
            Ok(Some(seen)) => {
                seen.iter().for_each(|s| self.came(s, from));
                // proven, whatever the step itself could tell
                (self.unsure, self.unsure_home, self.proven_step) = (None, false, true);
                self.notes.retain(|n| !n.starts_with(UNSURE_HOME));
                Ok(())
            }
            Ok(None) if self.hidden.is_some() && !self.sent => Err(self.untold(&format!("{} holds", asked(c)))),
            Ok(None) if !self.sent => Err(Error::new(Code::AssertFailed, format!("{what} had nothing to send, and {} did not hold", asked(c))).closest(c.text.as_ref().map_or(Vec::new(), |t| self.closest_to(t)))),
            Ok(None) => {
                let (how, mut only) = (self.how_it_stands(), self.only_in_banner());
                if let Some(why) = self.hidden {
                    only += &format!(". It can't be told now: {why}");
                }
                let closest = c.text.as_ref().map_or(Vec::new(), |t| self.closest_to(t));
                Err(Error::new(Code::NotConfirmed, format!("{what} was sent, and {} did not come within {} ms. {how}{only}. It may have worked: look, and don't send it again before you know", asked(c), from.elapsed().as_millis())).closest(closest))
            }
            // it was sent, and nothing can be seen
            Err(e) if e.code == Code::ProtectedScreen && self.sent => Err(Error { code: Code::NotConfirmed, detail: format!("{what} was sent, but whether it worked can't be seen. {}", e.detail), ..e }),
            Err(e) => Err(e),
        }
    }

    /// Waits until `c` holds. None: it didn't come in time.
    pub(super) fn prove(&mut self, c: &Condition, from: Instant, most: Duration) -> Result<Option<Vec<Seen>>> {
        let end = (from + most).max(Instant::now()).min(self.last_moment());
        let base = self.proof_base.clone();
        let (mut looked, mut last_look) = (0, false);
        loop {
            self.may_go_on()?;
            let f = self.now()?;
            if f.id() != looked || last_look {
                looked = f.id();
                let t = Instant::now();
                let holds = self.holds_all(c, &f, base.as_ref())?;
                // a text is proof enough, and in a region of its choice the agent knows what it asks for
                let weak = holds.is_some() && c.change && c.text.is_none() && c.region.is_none();
                let only_moves = match &base {
                    Some(b) if weak => !self.stays(b, &f)?,
                    _ => false,
                };
                if only_moves {
                    // the same picture may be the one that stays
                    looked = 0;
                }
                if let Some(seen) = holds.filter(|_| !only_moves) {
                    // the wait for the screen's answer is over
                    self.acted = None;
                    return Ok(Some(seen));
                }
                if (c.text.is_some() || c.gone.is_some()) && is_locked(&self.lines(&f)?.clone(), &f) && self.u.says_locked(Duration::ZERO) != Some(false) {
                    return Err(crate::unit::locked());
                }
                self.breathe(from, t.elapsed())?;
                if self.hidden.is_some() {
                    // the same picture can be all there is to see a moment later
                    looked = 0;
                }
            }
            if last_look {
                if c.text.is_some() || c.gone.is_some() {
                    self.sees_all(&f)?;
                }
                return Ok(None);
            }
            if Instant::now() >= end {
                last_look = true;
                continue;
            }
            self.pump(end.saturating_duration_since(Instant::now()))?;
        }
    }

    /// A page that never stands still would have every picture read. After a while, two thirds of the time are left alone.
    pub(super) fn breathe(&mut self, since: Instant, took: Duration) -> Result<()> {
        if since.elapsed() > Duration::from_secs(2) && self.moved.elapsed() < Duration::from_millis(200) { self.wait((took * 2).min(Duration::from_millis(500))) } else { Ok(()) }
    }

    /// For a wait that ended without what it was for.
    pub(super) fn how_it_stands(&self) -> &'static str {
        let changed = match (&self.proof_base, &self.last) {
            (Some(b), Some(l)) => self.changed_since(b, l, None),
            _ => true,
        };
        match (changed, self.moved.elapsed() < Duration::from_millis(500)) {
            (_, true) => "The screen is still moving",
            (true, _) => "The screen changed",
            _ => "Nothing on the screen changed",
        }
    }

    /// Repeats `press` until `c` holds, one at a time: each has to show before the next is sent. Holds it already, nothing is
    /// sent. The number of times. For steps of their own as well: sliders, wheels, going back.
    pub(super) fn until(&mut self, c: &Condition, max: Option<u32>, most: Option<Duration>, press: &mut dyn FnMut(&mut Self) -> Result<()>) -> Result<u32> {
        const ANEW: u32 = 3;
        let max = max.unwrap_or(REPEAT);
        // the first press is for the page that `if` saw
        let mut wanted = self.wanted_on.take();
        self.settle()?;
        let start = self.now()?;
        let mut own: Option<Vec<Rect>> = None;
        // how often another page came before the press
        let (mut n, mut turns) = (0, 0);
        let mut more = None;
        loop {
            if n > 0 {
                self.may_go_on()?;
            }
            self.banner = None;
            let mut f = self.whole_view()?;
            if let Some(r) = c.region
                && c.text.is_some()
            {
                // a lone digit is easily overlooked, and then this would go on past its goal
                let area = self.map(&f).native_rect(r);
                if !self.lines(&f)?.iter().any(|l| !l.bounds.intersect(&area).is_empty()) {
                    return Err(self.stopped(n, "Nothing can be read in that region, so it can't be told when to stop"));
                }
            }
            if let Some(seen) = self.holds_all(c, &f, Some(&start))? {
                let from = start.at();
                seen.iter().for_each(|s| self.came(s, from));
                return Ok(n);
            }
            // the page under it may be there already
            let end = Instant::now() + PROVE;
            while self.banner.is_some() && Instant::now() < end {
                self.pump(Duration::from_millis(100))?;
                f = self.visible()?;
                self.banner = None;
                if let Some(seen) = self.holds_all(c, &f, Some(&start))? {
                    let from = start.at();
                    seen.iter().for_each(|s| self.came(s, from));
                    return Ok(n);
                }
            }
            if self.banner.is_some() {
                let only = self.only_in_banner();
                return Err(self.stopped(n, &format!("Whether {} holds can't be told{only}", asked(c))));
            }
            // it may be there already
            if (c.text.is_some() || c.gone.is_some()) && !self.sees_all(&f)? {
                let why = self.untold(&format!("{} holds", asked(c)));
                return Err(if n == 0 { why } else { self.stopped(n, why.detail.split(". Input was").next().unwrap_or_default()) });
            }
            if n == max {
                // nothing more is sent, but what was asked for can still be on its way
                if more.is_some_and(|e| Instant::now() < e) {
                    self.pump(Duration::from_millis(100))?;
                    continue;
                }
                return Err(self.stopped(n, &format!("{} did not come", asked(c))));
            }
            // what moves anyway is no answer to a press. In a region of its choice the agent knows what it asks for
            if own.is_none() {
                own = Some(if c.region.is_some() { Vec::new() } else { self.movers()? });
            }
            let own = own.as_deref().unwrap_or_default();
            let before = self.now()?;
            let ((w, h), pt) = (size_of(&before), vision::point_scale(size_of(&before).0, size_of(&before).1));
            let all_moves = own.iter().map(Rect::area).sum::<f32>() > 0.5 * (w * h) as f32;
            if all_moves && n > 0 {
                return Err(self.stopped(n, "The page moves everywhere, so whether a press did anything can't be told: give a `region`"));
            }
            // the press is for the page on which the goal wasn't there. If another one came, that is looked at first. A page that moves as
            // a whole all the time can't be told from that
            self.all_turns = turns == ANEW;
            if wanted.as_ref().is_some_and(|w| turned(Thumb::of(&**w), &*f)) {
                return Err(press::other_page());
            }
            self.wanted_on = Some(f).filter(|_| !self.all_turns);
            let r = press(self);
            (self.all_turns, self.wanted_on) = (false, None);
            if r.is_err() && std::mem::take(&mut self.page_went) && turns < ANEW && wanted.is_none() {
                turns += 1;
                self.settle()?;
                continue;
            }
            r?;
            (turns, wanted) = (0, None);
            let sent = Instant::now();
            more = most.map(|m| sent + m);
            let mut held: Option<(Frame, Instant)> = None;
            // a change of any size, as a counter is small. The next one goes out only when this one was seen
            loop {
                if all_moves {
                    break;
                }
                let f = self.now()?;
                let Some(v) = changes(Thumb::of(&*before), &*f, &self.path) else { break };
                let area = c.region.map(|r| self.map(&f).native_rect(r));
                let v: Vec<Rect> = v.into_iter().filter(|r| area.is_none_or(|a| !r.intersect(&a).is_empty()) && !is_own(r, own, pt)).collect();
                // it has to come to rest: what wanders about for longer than it was watched never does. What lights up under
                // the finger comes at once, and what it leads to can come much later
                let rest = if v.iter().any(|r| !self.is_touched(r, &f)) { REST } else { self.pace.no_reaction };
                held = match held {
                    _ if v.is_empty() => None,
                    Some((g, t)) if !v.iter().any(|r| differs_in(Thumb::of(&*g), &*f, *r, &self.path)) => Some((g, t)),
                    _ => Some((f.clone(), Instant::now())),
                };
                if held.as_ref().is_some_and(|l| l.1.elapsed() >= rest) {
                    break;
                }
                if sent.elapsed() > self.pace.system {
                    if self.holds_all(c, &f, Some(&start))?.is_some() {
                        break;
                    }
                    return Err(self.stopped(n + 1, "The last one changed nothing on the screen"));
                }
                self.pump(Duration::from_millis(50))?;
            }
            // a thing that lights up is only the beginning
            self.settle()?;
            if all_moves {
                // it had its time to show
                self.wait(self.pace.better)?;
            }
            n += 1;
        }
    }

    fn stopped(&self, n: u32, why: &str) -> Error {
        let times = match n {
            0 => return Error::new(Code::AssertFailed, format!("{why}. Nothing was sent")),
            1 => "once".into(),
            n => format!("{n} times"),
        };
        Error::new(Code::NotConfirmed, format!("{why}. It was sent {times}: look before you go on"))
    }

    pub(super) fn run_until(&mut self, a: &Action, c: &Condition) -> Result<()> {
        let once = Action { until: None, max: None, ..a.clone() };
        let most = a.timeout_ms.map(Duration::from_millis);
        // nobody knows how many it will be, so a yes is for one of them
        let wish = self.wish.clone();
        let n = self.until(c, a.max, most, &mut |x| {
            x.wish.clone_from(&wish);
            // while recording, the app can end between two of them
            x.app_still_shows()?;
            x.run_for_proof(&once)
        })?;
        self.proven_step = true;
        self.notes.push(match n {
            0 => format!("{} was not needed: {} held already", called(&a.what), asked(c)),
            n => format!("{} {n} times", called(&a.what)),
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vision::Word;

    /// Words 10 wide per letter, 10 apart.
    fn lines(v: &[&str]) -> Vec<TextLine> {
        v.iter()
            .enumerate()
            .map(|(i, t)| {
                let (mut x, y, mut words) = (20.0, 100.0 + 25.0 * i as f32, Vec::new());
                for w in t.split_whitespace() {
                    let n = w.chars().count() as f32 * 10.0;
                    words.push(Word { text: w.into(), bounds: Rect::new(x, y, n, 20.0) });
                    x += n + 10.0;
                }
                TextLine { text: t.to_string(), bounds: Rect::new(20.0, y, x - 30.0, 20.0), confidence: 1.0, words }
            })
            .collect()
    }

    fn found(v: &[&str], text: &str) -> Option<String> {
        whole_words(&lines(v), text, None).into_iter().next().map(|f| f.0)
    }

    #[test]
    fn whole_words_count_and_the_line_is_named() {
        for (shown, asked) in [("Save", "Saved"), ("Disconnected", "Connected"), ("Unsaved", "Saved"), ("Delete", "Deleted"), ("unpaid", "paid")] {
            assert_eq!(found(&[shown], asked), None, "{shown} {asked}");
        }
        assert_eq!(found(&["Not delivered"], "Delivered").as_deref(), Some("Not delivered"));
        assert_eq!(found(&["Your iPhone is up to date"], "up to date").as_deref(), Some("Your iPhone is up to date"));
        // look-alikes are the reader's
        assert!(found(&["0rder p1aced"], "Order placed").is_some());
    }

    #[test]
    fn a_phrase_may_run_over_several_lines() {
        let v = ["Your payment was", "received and will be", "processed today"];
        assert_eq!(found(&v, "payment was received").as_deref(), Some("Your payment was received and will be processed today"));
        assert!(found(&v, "was received and will be processed").is_some());
        assert_eq!(found(&v, "payment processed"), None);
        // one word is never put together from two lines by us. A label that the phone broke in two is another matter
        assert_eq!(found(&["de", "nied it"], "denied"), None);
        let far = [&lines(&["Order"])[..], &[TextLine { bounds: Rect::new(20.0, 400.0, 60.0, 20.0), ..lines(&["placed"]).remove(0) }]].concat();
        assert!(whole_words(&far, "Order placed", None).is_empty());
    }

    #[test]
    fn scripts_without_spaces_have_no_whole_words() {
        assert_eq!(found(&["付款已完成"], "完成").as_deref(), Some("付款已完成"));
        assert_eq!(found(&["付款失败"], "完成"), None);
    }

    #[test]
    fn every_place_is_found() {
        let v = lines(&["Delivered", "Hello", "Delivered"]);
        assert_eq!(whole_words(&v, "Delivered", None).len(), 2);
        assert_eq!(whole_words(&lines(&["was", "paid today", "Thank you"]), "was paid", None).len(), 1);
    }

    #[test]
    fn typed_text_is_never_named() {
        let a = Do::Type { text: "secret".into(), verify: false, sensitive: false, newlines: false, submit: false, into: None, replace: false, code_from: None, confirm: false };
        assert_eq!(called(&a), "`type`");
        assert_eq!(called(&Do::Tap { target: Target { text: Some("Send".into()), ..Target::default() }, count: None }), "`tap` on 'Send'");
    }
}
