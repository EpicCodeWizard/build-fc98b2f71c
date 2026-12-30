//! A batch repeated in rounds until something holds. Every round proves itself, and at the first doubt it ends: a round too few
//! costs the agent a call, one too many can't be taken back.

use super::*;

/// Steps in one round, and in all of them.
const STEPS: usize = 8;
const ALL: u32 = 100;
const ROUNDS: u32 = 20;

/// What the screen looked like when a round began.
struct Start {
    f: Frame,
    lines: Arc<Vec<TextLine>>,
}

fn bad(why: impl Into<String>) -> Error {
    Error::new(Code::BadRequest, format!("`repeat`: {}. Nothing was sent", why.into()))
}

/// It checks by itself that it did what it says.
fn proves_itself(a: &Do) -> bool {
    matches!(a, Do::SetSwitch { .. } | Do::SetSlider { .. } | Do::Pick { .. } | Do::Go { .. } | Do::Back { .. })
}

/// Fails if what it names isn't there.
fn proves(a: &Action) -> bool {
    let hard = match &a.what {
        Do::WaitFor { text, gone, any, .. } => text.is_some() || gone.is_some() || !any.is_empty(),
        Do::Assert { text, gone, any, soft, .. } => !soft && (text.is_some() || gone.is_some() || !any.is_empty()),
        _ => false,
    };
    hard && a.only_if.is_none() && !a.optional
}

/// What may be done again and again without a new look by the agent. Everything that isn't named here may not.
fn repeatable(a: &Action) -> std::result::Result<(), &'static str> {
    if has_a_place(a) {
        return Err("a position or an `element` means the picture you had, and later rounds have another screen: name the target by its `text`");
    }
    if a.ask.is_some() {
        return Err("a step with `ask` is for one press, so it can't be in a round");
    }
    if a.until.is_some() {
        return Err("a step can't have `until` in a round: that would be a repetition within a repetition");
    }
    match &a.what {
        Do::Swipe { confirm: true, .. } | Do::Drag { confirm: true, .. } | Do::Type { confirm: true, .. } | Do::OpenUrl { confirm: true, .. } | Do::Answer { confirm: true, .. } => {
            Err("the user's yes is for one time, so no step in a round can have `confirm`")
        }
        Do::Type { code_from: Some(_), .. } | Do::Type { sensitive: true, .. } => Err("a secret is typed once, not in rounds"),
        Do::Type { submit: true, .. } | Do::Type { newlines: true, .. } => Err("Return can send, so a round can't press it"),
        Do::Key { keys, .. } if plan::Key::of(keys).is_return() => Err("Return can send, so a round can't press it"),
        Do::Read { save_to: Some(_), .. } | Do::OpenApp { fresh: true, .. } => Err("`save_to` and `fresh` don't go into a round"),
        Do::WaitFor { unlocked: true, .. } | Do::WaitFor { notification: Some(_), .. } => Err("a round can't wait for the user or for a notification"),
        Do::Tap { .. } | Do::DoubleTap { .. } | Do::LongPress { .. } | Do::Swipe { .. } | Do::Drag { .. } | Do::Scroll { .. } | Do::ScrollTo { .. } | Do::ScrollEnd { .. } => Ok(()),
        Do::Type { .. } | Do::Key { .. } | Do::Home | Do::OpenApp { .. } | Do::OpenUrl { .. } | Do::Read { .. } | Do::Go { .. } | Do::Back { .. } => Ok(()),
        Do::Reveal { .. } | Do::Choose { .. } | Do::Pick { .. } | Do::SetSwitch { .. } | Do::SetSlider { .. } | Do::Answer { .. } => Ok(()),
        Do::Wait { .. } | Do::WaitFor { .. } | Do::Assert { .. } => Ok(()),
        _ => Err("this step can't be in a round"),
    }
}

/// A place in a picture, also one that `element` stands for, means the screen of the first round, and nobody looks again before the others.
fn has_a_place(a: &Action) -> bool {
    fn there(v: &serde_json::Value) -> bool {
        match v {
            serde_json::Value::Object(o) => o.iter().any(|(k, v)| matches!(&**k, "at" | "to_at" | "element" | "frame_id") && !v.is_null() || there(v)),
            serde_json::Value::Array(l) => l.iter().any(there),
            _ => false,
        }
    }
    // what can't be judged doesn't go
    serde_json::to_value(a).map_or(true, |v| there(&v))
}

/// Before the phone is touched.
pub(crate) fn check(a: &BatchArgs, r: &Repeat) -> Result<()> {
    if a.resume.is_some() || a.record_to.is_some() {
        return Err(bad("it doesn't go with `resume` or `record_to`"));
    }
    let (n, max) = (a.actions.len(), r.max);
    if n > STEPS {
        return Err(bad(format!("a round has at most {STEPS} steps, this one has {n}")));
    }
    if !(1..=ROUNDS).contains(&max) || max * n as u32 > ALL {
        return Err(bad(format!("`max` is 1 to {ROUNDS}, and all rounds together have at most {ALL} steps")));
    }
    let u = &r.until;
    if u.text.is_none() == u.gone.is_none() || u.change || u.app.is_some() || u.region.is_some() || u.text.iter().chain(&u.gone).any(|t| t.trim().is_empty()) {
        return Err(bad("`until` takes `text` or `gone`, one of them and nothing else"));
    }
    for (i, a) in a.actions.iter().enumerate() {
        repeatable(a).map_err(|why| Error { detail: format!("Action {i}: {why}. Nothing was sent"), ..bad("") })?;
    }
    let Some(last) = a.actions.iter().rposition(|a| plan::sends(&a.what) && !matches!(a.what, Do::Read { .. } | Do::Scroll { .. } | Do::ScrollTo { .. } | Do::ScrollEnd { .. })) else {
        return Err(bad("no step in the round does anything on the phone but scroll: `read` and `scroll_to` go through a page by themselves"));
    };
    let own = &a.actions[last];
    // a step that may be left out proves nothing about the input before it
    let always = own.only_if.is_none() && !own.optional;
    if !(always && (own.expect.is_some() || proves_itself(&own.what))) && !a.actions[last + 1..].iter().any(proves) {
        return Err(bad(format!("every round has to prove itself: give step {last}, its last input, an `expect`, or put a `wait_for` or `assert` after it")));
    }
    Ok(())
}

impl Exec<'_> {
    /// Runs the steps again and again. `actions` grows with every round, so that each step of each has a place of its own. The
    /// number of rounds that were done to their end, and what ended it if not `until`.
    pub(super) fn rounds(&mut self, actions: &mut Vec<Action>, r: &Repeat, skipped: &mut Vec<usize>, completed: &mut usize) -> (u32, Result<()>) {
        let once = actions.clone();
        let mut starts: Vec<Start> = Vec::new();
        let (mut n, mut any, mut longest) = (0, false, Duration::ZERO);
        let app = self.u.front.known();
        let mut at_home = None;
        lock(&self.live.0).round = Some(once.len());
        loop {
            // the errors of the looks in between speak of what was sent before
            self.sent = any;
            match self.round_may_begin(r, n, &starts, app.as_deref(), &mut at_home, longest) {
                Ok(None) => return (n, Ok(())),
                Ok(Some(s)) => starts.push(s),
                Err(e) => return (n, Err(if any { Error { retryable: false, ..e } } else { e })),
            }
            if n > 0 {
                let mut l = lock(&self.live.0);
                l.actions.extend(once.iter().cloned());
                l.states.extend(once.iter().map(|_| (State::NotRun, false)));
                drop(l);
                actions.extend(once.iter().cloned());
                // what the rounds before have proven is told by their number
                self.checks.clear();
            }
            let (from, began) = (*completed, Instant::now());
            let done = self.run(actions, skipped, completed);
            let sent = lock(&self.live.0).states[from..].iter().any(|s| s.1);
            any |= sent;
            if let Err(e) = done {
                return (n, Err(e));
            }
            n += 1;
            longest = longest.max(began.elapsed());
            let mut told = HashSet::new();
            self.notes.retain(|n| told.insert(n.clone()));
            self.sent = any;
            if !sent {
                return (n, Err(Error::new(Code::NotConfirmed, format!("All steps of round {n} that do something were left out, so another one would do nothing either"))));
            }
            if self.unsure.is_some() || self.unsure_home {
                return (n, Err(self.round_ended(n, "it isn't sure what the last step did")));
            }
        }
    }

    fn round_ended(&self, n: u32, why: &str) -> Error {
        match n {
            0 => Error::new(Code::NotConfirmed, format!("No round was begun: {why}. Nothing was sent")),
            _ => Error { retryable: false, ..Error::new(Code::NotConfirmed, format!("Ended after round {n}: {why}. Look before you go on")) },
        }
    }

    /// None: the goal is reached. Else the screen that the next round begins with.
    fn round_may_begin(&mut self, r: &Repeat, n: u32, starts: &[Start], app: Option<&str>, at_home: &mut Option<bool>, longest: Duration) -> Result<Option<Start>> {
        self.check()?;
        self.may_go_on()?;
        self.u.may_look()?;
        self.core.barred(self.ask.client.id, self.u)?;
        self.app_still_shows()?;
        self.settle()?;
        self.banner = None;
        let f = self.whole_view()?;
        let reached = self.holds_all(&r.until, &f, None)?.is_some();
        // nothing is decided by what covers a part of the page for a moment
        if !reached && self.banner.is_some() {
            let only = self.only_in_banner();
            return Err(self.round_ended(n, &format!("whether `until` holds can't be told{only}")));
        }
        if !self.sees_all(&f)? {
            return Err(self.untold("`until` of the rounds holds"));
        }
        let f = self.now()?;
        let before: Vec<Frame> = starts.iter().rev().take(2).map(|s| s.f.clone()).collect();
        if n > 0 && self.popup_in(&f, &before)?.is_some() {
            let e = self.round_ended(n, "a box came up in front");
            return Err(self.with_question(e));
        }
        // an app that ended leaves the Home Screen, where almost everything is "gone"
        if app.is_some_and(|was| self.u.front.known().as_deref() != Some(was)) {
            return Err(self.round_ended(n, "the app that it began in isn't known to be in front any more"));
        }
        let home = self.u.home_shows(&f)?;
        let began = *at_home.get_or_insert(home == Some(true));
        if home == Some(true) && !began {
            return Err(self.round_ended(n, "the Home Screen is in front, so the app has ended or was left"));
        }
        if reached && r.until.gone.is_some() && home != Some(false) {
            let why = if home.is_some() { "`gone` says nothing on the Home Screen" } else { "`gone` can't be trusted, as it can't be told whether this is still the app" };
            return Err(self.round_ended(n, why));
        }
        if reached {
            return Ok(None);
        }
        if n == r.max {
            return Err(self.round_ended(n, "that is `max`, and `until` doesn't hold yet"));
        }
        let lines = self.lines(&f)?;
        if let Some(k) = starts.iter().position(|s| self.same_screen(s, &f, &lines)) {
            let which = if k + 1 == starts.len() { "it changed nothing that can be seen".to_owned() } else { format!("the screen is the one that round {} began with, so it goes round in circles", k + 1) };
            return Err(self.round_ended(n, &which));
        }
        // half a round is worse than none
        if n > 0 && self.last_moment().saturating_duration_since(Instant::now()) < longest + longest / 2 {
            return Err(self.round_ended(n, "one more might not fit into the time of this call. Send it again to go on"));
        }
        Ok(Some(Start { f, lines }))
    }

    /// Nothing tells it from this screen but a clock, a caret, our pointer or the reader's slips.
    fn same_screen(&self, s: &Start, f: &Frame, lines: &[TextLine]) -> bool {
        let Some(v) = changes(Thumb::of(&*s.f), &**f, &self.path) else { return false };
        let pt = vision::point_scale(size_of(f).0, size_of(f).1);
        // the bar with the clock
        let bar = 60.0 * pt;
        let v: Vec<&Rect> = v.iter().filter(|r| r.bottom() > bar).collect();
        if v.iter().any(|r| r.w > 10.0 * pt && r.w.max(r.h) >= 20.0 * pt) {
            return false;
        }
        // a small change counts where the words there are others
        let there = |all: &[TextLine], r: &Rect| all.iter().filter(|l| !l.bounds.intersect(r).is_empty()).map(|l| l.text.trim().to_owned()).collect::<Vec<_>>();
        !v.iter().any(|r| there(&s.lines, r) != there(lines, r))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn args(actions: Value, repeat: Value) -> BatchArgs {
        let actions = actions.as_array().unwrap().iter().map(|a| proto::item::action(a.clone()).unwrap()).collect();
        BatchArgs { actions, repeat: Some(serde_json::from_value(repeat).unwrap()), ..BatchArgs::default() }
    }

    fn checked(actions: Value, repeat: Value) -> Result<()> {
        let a = args(actions, repeat);
        plan::validate(&a.actions)?;
        check(&a, a.repeat.as_ref().unwrap())
    }

    #[test]
    fn what_can_not_be_repeated_is_refused_before_anything_is_sent() {
        let to = json!({ "until": { "text": "End" }, "max": 5 });
        let tap = json!({ "do": "tap", "text": "Next", "expect": { "change": true } });
        assert!(checked(json!([tap]), to.clone()).is_ok());
        for ok in [
            json!([{ "do": "tap", "text": "Next" }, { "do": "wait_for", "text": "Page" }]),
            json!([{ "do": "tap", "text": "Next" }, { "do": "read" }, { "do": "assert", "gone": "Loading" }]),
            json!([{ "do": "go", "path": ["Row"] }, { "do": "set_switch", "text": "Backup", "on": true }, { "do": "back" }]),
        ] {
            assert!(checked(ok.clone(), to.clone()).is_ok(), "{ok}: {:?}", checked(ok.clone(), to.clone()));
        }
        for (no, why) in [
            // without a proof after the last input
            (json!([{ "do": "tap", "text": "Next" }]), "prove itself"),
            (json!([tap, { "do": "tap", "text": "Other" }]), "prove itself"),
            (json!([{ "do": "tap", "text": "Next" }, { "do": "wait", "ms": 500 }]), "prove itself"),
            (json!([{ "do": "tap", "text": "Next" }, { "do": "wait_for", "stable": true }]), "prove itself"),
            (json!([{ "do": "tap", "text": "Next" }, { "do": "assert", "text": "Page", "soft": true }]), "prove itself"),
            (json!([{ "do": "tap", "text": "Next" }, { "do": "wait_for", "text": "Page", "if": "Page" }]), "prove itself"),
            (json!([{ "do": "back", "optional": true }]), "prove itself"),
            // nothing is done
            (json!([{ "do": "wait_for", "text": "End" }]), "does anything"),
            (json!([{ "do": "scroll", "direction": "down", "expect": { "change": true } }]), "scroll"),
            // for one time
            (json!([{ "do": "tap", "text": "Send", "ask": "send it", "expect": "Sent" }]), "`ask`"),
            (json!([{ "do": "tap", "text": "More", "until": { "gone": "More" }, "max": 3 }]), "`until`"),
            (json!([{ "do": "swipe", "direction": "left", "text": "Row", "confirm": true, "expect": "Gone" }]), "`confirm`"),
            (json!([{ "do": "answer", "text": "Buy", "confirm": true }, tap]), "`confirm`"),
            (json!([{ "do": "type", "text": "x", "sensitive": true, "expect": "x" }]), "secret"),
            (json!([{ "do": "type", "text": "x", "submit": true, "expect": "x" }]), "Return"),
            (json!([{ "do": "key", "keys": "return", "expect": "x" }]), "Return"),
            (json!([{ "do": "key", "keys": "cmd+enter", "expect": "x" }]), "Return"),
            (json!([{ "do": "tap", "at": [100, 200], "expect": "Page" }]), "position"),
            (json!([{ "do": "tap", "element": 3, "expect": "Page" }]), "position"),
            (json!([{ "do": "drag", "text": "Row", "to_at": [100, 200], "expect": "Page" }]), "position"),
            (json!([{ "do": "tap", "text": "Next", "if": "Next", "expect": "Page" }]), "prove itself"),
            (json!([{ "do": "tap", "text": "Next", "optional": true, "expect": "Page" }]), "prove itself"),
            (json!([{ "do": "press", "text": "x" }, tap]), "can't be in a round"),
            (json!([{ "do": "close_app", "name": "Notes" }, tap]), "can't be in a round"),
            (json!([{ "do": "system_menu", "item": "volume_up" }, tap]), "can't be in a round"),
            (json!([{ "do": "screenshot" }, tap]), "can't be in a round"),
            (json!([{ "do": "spotlight" }, tap]), "can't be in a round"),
            (json!([{ "do": "wait_for", "unlocked": true }, tap]), "wait for the user"),
        ] {
            let e = checked(no.clone(), to.clone()).expect_err(&no.to_string());
            assert!(e.code == Code::BadRequest && e.detail.contains(why), "{no}: {}", e.detail);
        }
        for no in [
            json!({ "until": { "text": "End" }, "max": 0 }),
            json!({ "until": { "text": "End" }, "max": 21 }),
            json!({ "until": {}, "max": 5 }),
            json!({ "until": { "text": " " }, "max": 5 }),
            json!({ "until": { "text": "a", "gone": "b" }, "max": 5 }),
            json!({ "until": { "change": true }, "max": 5 }),
        ] {
            assert!(checked(json!([tap]), no.clone()).is_err(), "{no}");
        }
        let long = Value::Array(vec![tap.clone(); 9]);
        assert!(checked(long, to).is_err());
        assert!(checked(Value::Array(vec![tap; 8]), json!({ "until": { "text": "End" }, "max": 13 })).is_err());
    }
}
