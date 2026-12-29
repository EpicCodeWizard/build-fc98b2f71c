//! The actions one by one, and the batch around them.

use super::*;

pub(super) const FIND: Duration = Duration::from_millis(3000);
/// For a code to arrive.
const CODE: Duration = Duration::from_secs(30);

impl Exec<'_> {
    pub(super) fn run_one(&mut self, a: &Action) -> Result<()> {
        let most = a.timeout_ms.map(Duration::from_millis);
        let find = most.unwrap_or(FIND);
        match &a.what {
            Do::Tap { target, .. } => {
                let s = self.arrive(target, find)?;
                self.press_at(s, false, |h, p| h.tap(p, 1))?;
                self.label = target.text.clone();
                Ok(())
            }
            Do::DoubleTap { target } => {
                let s = self.arrive(target, find)?;
                self.press_at(s, false, |h, p| h.tap(p, 2))
            }
            Do::LongPress { target, ms } => {
                let s = self.arrive(target, find)?;
                let hold = Duration::from_millis(ms.unwrap_or(800).min(9000));
                self.press_at(s, true, move |h, p| h.long_press(p, hold))
            }
            Do::Press { target } => {
                let s = self.arrive(target, find)?;
                self.finger_from(s.point(), s.size)?;
                self.holding = true;
                self.held_from = Some(s.point());
                self.press_at(s, false, |h, p| h.press(p))
            }
            Do::Move { target, confirm } => {
                let s = self.locate(target, find, false)?;
                // here and not at `release`: a finger that is not let go lifts by itself after a while
                if let (true, Some(from)) = (self.holding, self.held_from) {
                    row_safe(from, s.point(), s.size, *confirm)?;
                }
                self.input_at(s, false, |h, p| h.point(p))
            }
            Do::Release => {
                self.holding = false;
                self.input(false, |h| h.release())
            }
            Do::Drag { from, to, hold_ms, ms, confirm, .. } => {
                let b = self.locate(to, find, false)?;
                // before the pointer moves, and again below from where it really begins
                let first = self.locate(from, find, false)?;
                let icons = *hold_ms >= 400 && self.is_home()?;
                row_safe(first.point(), b.point(), b.size, *confirm || icons)?;
                self.reach(&[first.point(), b.point()], b.size)?;
                let b = self.drag_goal(from, to, find)?;
                // what is picked up comes last: nothing may change between its check and the press
                let a = self.arrive(from, find)?;
                self.u.beyond(b.point(), b.size)?;
                row_safe(a.point(), b.point(), b.size, *confirm || icons)?;
                self.finger_from(a.point(), a.size)?;
                self.may_open &= b.p.1 - a.p.1 > (b.p.0 - a.p.0).abs();
                self.path.go(a.p);
                self.path.go(b.p);
                let (hold, took) = (Duration::from_millis(*hold_ms), Duration::from_millis(ms.unwrap_or(400)));
                // a short stop at the end, so it drops there and doesn't fly on
                let way = no_tap(a.point(), b.point(), a.size, self.u.mouse() == Mouse::Taken)?;
                self.input(true, move |h| h.drag(&way, hold, took, Duration::from_millis(150)))
            }
            Do::Swipe { direction, from, distance, confirm } => {
                let aside = matches!(direction, Direction::Left | Direction::Right);
                let s = match from {
                    // at that height, so that it ends well away from the side
                    Some(t) if aside && distance.is_none() => {
                        let s = self.locate(t, find, false)?;
                        Some(Spot { p: (s.size.0 as f32 * if *direction == Direction::Left { 0.85 } else { 0.15 }, s.p.1), ..s })
                    }
                    Some(t) => Some(self.locate(t, find, false)?),
                    None => None,
                };
                let f = self.now()?;
                let size = size_of(&f);
                let across = if matches!(direction, Direction::Up | Direction::Down) { size.1 } else { size.0 } as f32;
                let least = NO_TAP * vision::point_scale(size.0, size.1) / across;
                let far = distance.unwrap_or(0.5).max(least).min(1.0) as f64;
                let (dx, dy) = match direction {
                    Direction::Up => (0.0, -far),
                    Direction::Down => (0.0, far),
                    Direction::Left => (-far, 0.0),
                    Direction::Right => (far, 0.0),
                };
                // without a start the way is centred
                let mut a = s.map_or((0.5 - dx / 2.0, 0.5 - dy / 2.0), |s| s.point());
                if aside && s.is_none() && far <= 1.0 - ROW_END - 0.045 {
                    // as near to the middle as the way allows, and never into the side
                    a.0 = if dx < 0.0 { a.0.max(ROW_END + far) } else { a.0.min(1.0 - ROW_END - far) };
                }
                if aside && distance.is_some_and(|d| d < least) {
                    // it goes further than asked so that iOS takes it for no tap, and must not end in the side by that
                    a.0 = if dx < 0.0 { a.0.max(ROW_END + far) } else { a.0.min(1.0 - ROW_END - far) };
                }
                let b = ((a.0 + dx).clamp(0.01, 0.99), (a.1 + dy).clamp(0.01, 0.99));
                let px = |p: Point| (p.0 as f32 * size.0 as f32, p.1 as f32 * size.1 as f32);
                row_safe(a, b, size, *confirm)?;
                self.finger_from(a, size)?;
                if s.is_none() {
                    self.basis = Some(Basis::Seen(f));
                }
                self.reach(&[a, b], size)?;
                self.arrive_at(Spot { p: px(a), size })?;
                let before = self.now()?;
                self.u.beyond(b, size)?;
                self.path.go(px(b));
                // from close to the edge there is no room for that much
                let way = no_tap(a, b, size, self.u.mouse() == Mouse::Taken)?;
                self.input(true, move |h| h.drag(&way, Duration::ZERO, Duration::from_millis(200), Duration::ZERO))?;
                if aside && s.is_some() { self.after_a_swipe(&before, px(a)) } else { Ok(()) }
            }
            Do::Scroll { direction, amount, at } => {
                let s = match at {
                    Some(t) => Some(self.locate(t, find, false)?),
                    None => None,
                };
                match self.scroll(*direction, amount.unwrap_or(0.7) as f64, s, EXACT)? {
                    Moved::No => self.notes.push("Nothing moved: the list is at its end".into()),
                    Moved::Stuck => return Err(Error::new(Code::TargetNotFound, format!("Nothing moved: {}", self.stuck()))),
                    Moved::ToTheEnd => self.notes.push("The list reached the end".into()),
                    Moved::Yes => {}
                }
                Ok(())
            }
            Do::ScrollTo { target, direction, max_scrolls } => self.scroll_to(target, *direction, max_scrolls.unwrap_or(15).min(100)),
            Do::Type { into, code_from: Some(app), confirm, .. } => self.type_code(into.as_ref(), app, *confirm, most.unwrap_or(CODE)),
            Do::Type { text, into: Some(t), replace, sensitive, submit, .. } => self.type_into(t, &field::Typing { text, replace: *replace, sensitive: *sensitive, submit: *submit }, find),
            Do::Type { text, verify, sensitive, submit, .. } => {
                self.type_text(text, *verify, *sensitive, *submit)?;
                let other = self.u.known_facts().and_then(|f| f.language).filter(|l| !l.to_ascii_lowercase().starts_with("en"));
                if let Some(l) = other.filter(|_| !*verify) {
                    self.notes.push(format!("Not sure that the text arrived as typed: the keys are those of a US keyboard, and the phone is set to '{l}'. Check it, or use `verify`"));
                }
                Ok(())
            }
            Do::Key { keys, times } => {
                self.not_locked()?;
                let (k, n) = (keys.clone(), times.unwrap_or(1));
                let parts: Vec<String> = k.to_ascii_lowercase().split('+').map(|p| p.trim().to_owned()).collect();
                if matches!(&parts[..], [m, s] if s == "space" && matches!(m.as_str(), "cmd" | "command" | "ctrl" | "control")) {
                    (self.may_open, self.opens) = (true, Opens::Key);
                }
                let homewards = n == 1 && matches!(&parts[..], [m, h] if h == "h" && (m == "cmd" || m == "command"));
                let swap = self.u.host.swapped(&self.u.udid);
                if homewards && swap.is_some() {
                    // it can lead to Spotlight, with the user's searches on it. This way goes on from there
                    return self.home();
                }
                if swap.is_none() && parts.iter().any(|p| matches!(p.as_str(), "cmd" | "command" | "ctrl" | "control")) {
                    let known_home = lock(&self.u.home).as_ref().is_some_and(|h| !h.is_empty()) || lock(&self.u.home_look).is_some();
                    if homewards && known_home {
                        return self.find_swap();
                    }
                    self.notes.push("Not sure that this shortcut arrived as meant: this iPhone may have Ctrl and Cmd swapped. To find out, press Cmd+H twice, each time from an app where no text field is active".into());
                }
                if !parts.iter().any(|p| matches!(p.as_str(), "return" | "enter")) {
                    return self.input(n > 1, move |h| (0..n).try_for_each(|_| h.key(&k)));
                }
                // what the agent saw last may have the question on it, and then this is its answer
                let known = self.now().ok().filter(|f| self.sight.last().is_some_and(|s| vision::still(s.thumb(), Thumb::of(&**f))));
                let known = known.or_else(|| self.typed_on.clone());
                (0..n).try_for_each(|_| self.press_return(&k, known.as_ref()))
            }
            Do::Home => self.home(),
            Do::Spotlight => {
                self.not_locked()?;
                if self.spotlight_key()? { Ok(()) } else { Err(Error::new(Code::TargetNotFound, "Spotlight did not open")) }
            }
            Do::AppSwitcher => {
                self.notes.push("The app switcher shows the user's other apps: no picture of it is given, and it is left at the end of the batch".into());
                self.open_switcher()
            }
            Do::OpenApp { name, fresh } => self.open_app(name, *fresh),
            Do::OpenUrl { url, confirm } => self.open_url(url, *confirm),
            Do::SystemMenu { item } => self.system(*item),
            Do::Wait { ms } => {
                self.acted = None;
                let end = Instant::now() + Duration::from_millis(*ms);
                while Instant::now() < end {
                    self.may_go_on()?;
                    self.pump(end.saturating_duration_since(Instant::now()).min(Duration::from_millis(100)))?;
                }
                Ok(())
            }
            Do::WaitFor { text, gone, image, stable, change, region, app: _, unlocked, notification, any, stop_on } => {
                let w = Wish {
                    text: text.as_deref(),
                    gone: gone.as_deref(),
                    image: image.as_deref(),
                    stable: *stable,
                    change: *change,
                    region: *region,
                    unlocked: *unlocked,
                    notification: notification.as_deref(),
                    any,
                    stop_on,
                };
                self.wait_for(w, most.unwrap_or(WAIT_FOR))
            }
            Do::Assert { .. } => self.assert(&a.what),
            Do::Screenshot { .. } => {
                let f = self.now()?;
                match self.spotlight_part(&f)? {
                    Part::All => {}
                    Part::Upper(r) => return self.show_part(&f, r).map(drop),
                    Part::Nothing => return Err(Error::new(Code::ProtectedScreen, HIDDEN)),
                }
                let f = self.u.presentable(f)?;
                let s = self.encode(|u| u.shots.whole(&f))?;
                self.images.push(crate::screen::image_of(&s));
                Ok(())
            }
            Do::Zoom { region } => {
                let f = self.now()?;
                let mut area = self.map(&f).native_rect(*region);
                match self.spotlight_part(&f)? {
                    Part::All => {}
                    Part::Upper(r) if area.y < r.bottom() - 1.0 => area.h = area.h.min(r.bottom() - area.y),
                    _ => return Err(Error::new(Code::ProtectedScreen, HIDDEN)),
                }
                let f = self.u.presentable(f)?;
                let (s, _) = self.encode(|u| u.shots.zoom(&f, area))?;
                self.images.push(crate::screen::image_of(&s));
                Ok(())
            }
            Do::Keyboard { mode } => {
                let mode = *mode;
                self.input(true, move |h| h.keyboard(mode))
            }
            Do::Read { text, direction, region, save_to } => self.read(text.as_deref(), *direction, *region, save_to.as_deref(), a),
            Do::ScrollEnd { to, at } => self.scroll_end(*to, at.as_ref(), find),
            Do::Go { path } => self.go(path, find),
            Do::Back { times } => self.back(times.unwrap_or(1), a),
            Do::Reveal { target, side } => self.reveal(target, *side, find),
            Do::Choose { target, path, hold } => self.choose(target, path, *hold, find),
            Do::Pick { target, value, by } => self.pick(target, value.as_deref(), *by, find),
            Do::SetSwitch { target, on } => self.set_switch(target, *on, find),
            Do::SetSlider { target, share } => self.set_slider(target, *share, a),
            Do::Answer { text, confirm } => self.answer(text, *confirm, find),
            Do::CloseApp { name } => self.close_app(name),
            Do::Run { .. } | Do::Pause | Do::Skip => Err(todo::not_built(&a.what)),
        }
    }

    /// For a developer who asked for it.
    pub(super) fn report(&self, action: &str, e: &Error) {
        // neither numbers nor pictures of a lock screen
        if !debug::on() || self.u.may_look().is_err() || self.u.code.any() {
            return;
        }
        let code = serde_json::to_value(e.code).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
        debug::note("failed", json!({ "action": action, "code": code }));
        let app = lock(&self.u.app).clone();
        if debug::may_show(app.as_deref()) && !self.u.private.load(Relaxed) && !self.u.spotlight.load(Relaxed) {
            let after = self.u.eyes.latest().filter(|f| self.u.awake.was_open(f.at()));
            let lines = after.as_ref().and_then(|f| self.u.read(f).ok());
            debug::save(app.as_deref(), action, &code, self.before.as_ref(), after.as_ref(), lines.as_deref().map_or(&[], |l| l.as_slice()));
        }
    }

    pub(super) fn run(&mut self, actions: &[Action], skipped: &mut Vec<usize>, completed: &mut usize) -> Result<()> {
        let mut settle = true;
        self.steps = actions.len();
        for (i, a) in actions.iter().enumerate().skip(*completed) {
            (self.sent, self.reconnected, self.proven_step, self.cut_off, self.banner, self.hidden) = (false, false, false, false, None, None);
            (self.step, self.began, self.beat) = (i, Instant::now(), Instant::now());
            if let Some((_, s)) = self.earlier.take_if(|e| e.0 <= i) {
                (self.sight, self.touched) = (s, true);
            }
            self.check()?;
            self.may_go_on()?;
            lock(&self.live.0).step(i, State::Running, false);
            // the recorder writes the phone's own video, so nothing can be left out of it
            if plan::goes_private(&a.what) && self.u.eyes.recording().is_some() {
                return Err(Error::new(Code::NotPermitted, "A recording is running, and this can show Spotlight or the app switcher with private things in it. Stop the recording, do this, and start a new one"));
            }
            if self.u.switcher.load(SeqCst) {
                // nothing in it is read out or shown, not even whether a text is there
                if plan::looks_at(&a.what) || a.only_if.is_some() || a.expect.is_some() || a.until.is_some() {
                    return Err(Error::new(Code::NotPermitted, "The app switcher shows the user's other apps, so nothing in it is read or shown. `close_app` quits an app, `open_app` opens one, and `home` leaves"));
                }
            } else if !plan::waits_for_user(&a.what) {
                self.u.may_look()?;
            }
            (self.ask.progress)(i as f64, actions.len() as f64, plan::name(&a.what).into());
            let t = Instant::now();
            if !settle {
                self.acted = None;
            } else if i > 0 && !plan::looks_itself(a) {
                self.settle()?;
            }
            if let Some(c) = &a.only_if
                && !self.wanted(c)? {
                    lock(&self.live.0).step(i, State::Skipped, false);
                    skipped.push(i);
                    *completed += 1;
                    continue;
                }
            self.before = if debug::on() { self.u.eyes.latest() } else { None };
            // a look doesn't change what is in front
            if !plan::looks_only(&a.what)
                && let Some(name) = self.unsure.take()
            {
                self.not_sure(false, &name);
            }
            if !plan::looks_only(&a.what) {
                self.unsure_home = false;
            }
            if !matches!(a.what, Do::Type { into: Some(_), .. }) {
                self.form_done()?;
            }
            // unlocking is no part of the step
            self.sent = false;
            lock(&self.live.0).step(i, State::Running, false);
            let r = self.while_recording(&a.what).and_then(|()| match (&a.until, &a.expect) {
                (Some(c), _) if plan::repeats(&a.what) => self.run_until(a, c),
                (_, Some(c)) => self.run_proved(a, c),
                _ => self.run_marked(a),
            });
            self.drop_unproven();
            self.detour = false;
            // what can't be seen may be there
            let r = match r {
                Err(e) if a.optional && e.code == Code::TargetNotFound && !self.sent => match self.last.clone() {
                    Some(f) if !self.sees_all(&f)? => Err(self.untold("its target is there")),
                    _ => Err(e),
                },
                r => r,
            };
            match r {
                Err(e) if a.optional && e.code == Code::TargetNotFound && !self.sent => {
                    lock(&self.live.0).step(i, State::Skipped, false);
                    skipped.push(i);
                    *completed += 1;
                    settle = true;
                    continue;
                }
                r => r.inspect_err(|e| self.report(plan::name(&a.what), e)).map_err(|e| self.with_question(e))?,
            }
            lock(&self.live.0).step(i, if self.proven_step { State::Proven } else { State::Done }, self.sent);
            settle = a.settle != Some(false);
            *completed += 1;
            self.core.trace.since(Stage::Action, t);
        }
        self.form_ends()?;
        if !settle {
            self.acted = None;
        }
        Ok(())
    }

    /// The pointer goes out of the way while the screen comes to rest.
    pub(super) fn finish(&mut self) -> Result<()> {
        self.check()?;
        if self.touched && !self.holding {
            // where it comes from isn't known the first time
            if lock(&self.u.parked).is_none() {
                self.settle()?;
            }
            let t = Instant::now();
            // a pointer in the way is no reason to fail a batch that is done
            let from_nowhere = self.park_known().unwrap_or_default();
            self.clock.input += t.elapsed();
            if let Some(f) = from_nowhere {
                // settled once it has been seen to move
                (self.acted, self.cause) = (Some((f, t)), Cause::Other);
            }
        }
        self.settle()
    }
}

impl Core {
    /// The number of the newest notification. Refused before anything is sent if the phone shares none, or if two apps have
    /// the name that a step waits for.
    fn heard(&self, u: &Unit, actions: &[Action], cancelled: &dyn Fn() -> bool) -> Result<u64> {
        let inbox = u.inbox()?;
        if inbox.state() == Tri::Off {
            let what = format!("On the iPhone, open Settings > Bluetooth, tap the (i) next to \"{}\" and turn on Share System Notifications", self.host.pc_name());
            return Err(Error::new(Code::NotificationsOff, "The phone does not share its notifications with this PC, so none can be waited for. Nothing was sent").user(what));
        }
        // right after connecting the phone still tells what it has
        let end = Instant::now() + Duration::from_secs(5);
        let number = loop {
            match inbox.arrived() {
                Some(a) => break a.number,
                None if Instant::now() > end || cancelled() => return Err(Error::new(Code::PhoneNotReady, "The phone doesn't tell of its notifications yet, so none can be waited for. Nothing was sent")),
                None => std::thread::sleep(Duration::from_millis(50)),
            }
        };
        for a in actions {
            if let Do::WaitFor { notification: Some(app), .. } = &a.what
                && let Err(e) = inbox.arrives(app, Some(number), Duration::ZERO, cancelled)
                && e.code != Code::WaitTimeout
            {
                return Err(e);
            }
        }
        Ok(number)
    }

    pub(crate) fn batch(&self, ask: &Ask, mut a: BatchArgs) -> Result<Answer> {
        let rest = match &a.resume {
            Some(id) => Some(self.runs.rest(ask.client, id, &a.actions)?),
            None => None,
        };
        if let Some(r) = &rest {
            a.actions = r.actions.clone();
            a.phone = Some(r.udid.clone());
        }
        // a step that is left out is still in the list, and its own list was checked when it came
        plan::validate(&a.actions)?;
        let u = self.choose(ask.client.id, a.phone.as_deref())?;
        if self.paused.load(Relaxed) {
            return Err(paused());
        }
        let default = self.memory(ask.client.id, |m| m.default_view);
        // the text that was asked for is the answer; an error still brings the default view
        let reads = matches!(a.actions.last(), Some(Action { what: Do::Read { .. }, .. }));
        let observe = a.observe.unwrap_or(if reads { Observe::None } else { default });
        let _lease = u.take(ask.client, observe != Observe::Image, &self.trace)?;
        self.poke();
        let _turn = u.my_turn(ask.cancelled)?;
        let hands = self.input_ready(&u)?;
        let listens = a.actions.iter().any(|a| matches!(a.what, Do::WaitFor { notification: Some(_), .. }));
        let told = if listens { self.heard(&u, &a.actions, ask.cancelled)? } else { 0 };
        u.picture(ask.cancelled)?;

        let t = Instant::now();
        let sight = self.sight(ask.client.id, &u.udid, |s| s.clone());
        let live = self.runs.start(ask.client, &u.udid, &a.actions, rest.as_ref().map(|r| r.states.clone()), rest.as_ref().map_or(sight, |r| r.sight.clone()));
        let id = lock(&live.0).id.clone();
        let mut x = Exec::new(self, &u, ask, hands, live);
        x.told = told;
        let (mut skipped, mut completed) = (Vec::new(), 0);
        if let Some(r) = rest {
            r.begins();
            completed = r.from;
            skipped = r.states.iter().take(r.from).enumerate().filter(|s| s.1.0 == State::Skipped).map(|s| s.0).collect();
            if r.new == 0 {
                x.sight = r.sight.clone();
            }
            x.earlier = Some((r.from + r.new.max(1), r.sight));
        }
        let mut r = x.run(&a.actions, &mut skipped, &mut completed);
        let index = completed.min(a.actions.len() - 1);
        if r.is_ok() {
            r = match x.finish() {
                // what was asked for is done; the end of the list has no action to blame
                Err(e) if !matches!(e.code, Code::ProtectedScreen) => Err(e),
                _ => Ok(()),
            };
        }
        // whatever went wrong, that it is locked is the reason, and the error may quote its screen
        let user_only = |i: usize| a.actions.get(i).is_some_and(|a| plan::waits_for_user(&a.what));
        let own_reason = |c: Code| matches!(c, Code::Cancelled | Code::ControlPaused | Code::CaptureLost);
        if let Err(e) = &r
            && !own_reason(e.code)
            && !user_only(index)
            && let Err(l) = u.is_open()
        {
            r = Err(l);
        }
        // a wait that goes on in the next call: there is nothing to see yet
        let later = x.cut_off && r.as_ref().is_err_and(|e| e.code == Code::WaitTimeout);
        let mut failed = r.err().map(|error| {
            x.hands.release_all();
            x.holding = false;
            let mut error = error;
            if error.code == Code::Cancelled && (self.stopping.load(Relaxed) || self.finishing.load(Relaxed)) {
                error.retryable = false;
                let part = if x.sent { ", and part of the next one may have been" } else { "" };
                error.detail += &format!(". {completed} of {} steps were done{part}", a.actions.len());
            // these say themselves what to do
            } else if matches!(error.code, Code::NotConfirmed) || later {
                error.retryable = later && !x.sent;
            } else if completed > 0 && x.touched {
                // the whole batch again would tap Send again
                error.retryable = false;
                error.detail += ". The steps before it were done: look first, and don't send them again";
            } else if x.sent && plan::may_be_half_done(&a.actions[index].what) {
                error.retryable = false;
                error.detail += ". Part of it may have been done: look before you send it again";
            }
            lock(&x.live.0).step(index, State::Failed, x.sent);
            Failed { index, sent: x.sent, error }
        });
        // a step alone is as easily sent again
        let resume = failed.as_ref().filter(|f| f.index + 1 < a.actions.len()).map(|_| id);
        let clean = x.leave_spotlight();
        if !clean && !u.switcher.load(SeqCst) && !u.spotlight.load(Relaxed) {
            // the next batch has to know, too
            u.spotlight_opens();
        }
        let unsure = x.unsure.take().filter(|_| failed.is_none() && clean);
        if let Some(name) = &unsure {
            x.not_sure(true, name);
        }
        // after an error the agent needs to see where it stands, whatever it asked for
        let kind = if (failed.is_some() || unsure.is_some() || x.unsure_home) && observe == Observe::None { default } else { observe };
        let gone = later || failed.as_ref().is_some_and(|f| matches!(f.error.code, Code::Cancelled | Code::CaptureLost));
        let mut images = std::mem::take(&mut x.images);
        let mut view = None;
        if x.left_open {
            x.notes.push("Spotlight is left open. Only its upper part is shown, as further down it has private things".into());
        } else if !gone && !clean {
            x.notes.push(if u.switcher.load(SeqCst) { "No image: the app switcher may still be open, and it shows the user's other apps" } else { "No image: Spotlight may still be open, and it shows private suggestions" }.into());
        } else if !gone && kind != Observe::None {
            let v = Instant::now();
            let text = kind != Observe::Image && a.observe.is_none();
            let part = if u.spotlight.load(Relaxed) && u.eyes.state() != VideoState::Black { x.whether_it_opened().map(|(f, p)| Some((p, f))) } else { Ok(None) };
            match part {
                Ok(None | Some((Part::All, _))) => match self.observe(ask, &u, kind, failed.is_some(), text) {
                Ok((shown, image)) => {
                    images.extend(image);
                    view = Some(shown);
                }
                Err(e) => x.notes.push(e.detail),
                },
                Ok(Some((Part::Upper(r), f))) => {
                    let mut v = View { frame_id: f.id(), ..View::default() };
                    match self.upper_part(ask, &u, &f, r, kind, text, &mut v) {
                        Ok(i) => images.extend(i),
                        Err(e) => x.notes.push(e.detail),
                    }
                    view = Some(v);
                    x.notes.push(UPPER.into());
                }
                Ok(Some((Part::Nothing, _))) => x.notes.push(HIDDEN.into()),
                Err(e) => x.notes.push(e.detail),
            }
            let d = self.trace.since(Stage::View, v);
            if kind == Observe::Image { x.clock.encode += d } else { x.clock.vision += d }
        }
        // the last word: it may have locked while the answer was made, or by its last step
        if let Err(e) = u.is_open() {
            images.clear();
            view = None;
            x.checks = Default::default();
            x.notes = vec![e.detail.clone()];
            if let Some(f) = failed.as_mut().filter(|f| !own_reason(f.error.code) && f.error.code != Code::PhoneLocked && !user_only(f.index)) {
                f.error = Error { retryable: false, ..e };
            }
            self.sight(ask.client.id, &u.udid, |s| *s = Default::default());
        }
        let ms = |d: Duration| d.as_secs_f32() * 1000.0;
        let body = BatchResult {
            ok: failed.is_none(),
            completed,
            skipped,
            failed,
            ms: ms(t.elapsed()),
            timing_ms: TimingMs { input: ms(x.clock.input), waiting_on_phone: ms(x.clock.wait), vision: ms(x.clock.vision), encode: ms(x.clock.encode) },
            view,
            // the line about Home comes later than the picture, and until then the log still names the app before
            front: if clean && !gone && lock(&u.app).is_some() { u.front.known() } else { None },
            notes: std::mem::take(&mut x.notes),
            reads: std::mem::take(&mut x.reads),
            checks: std::mem::take(&mut x.checks),
            resume,
            ..BatchResult::default()
        };
        self.trace.since(Stage::Batch, t);
        x.live.end((ask.cancelled)());
        Ok(Answer { images, ..Answer::json(&body)? })
    }
}
