//! The actions one by one, and the batch around them.

use super::pictures::Leave;
use super::*;

pub(super) const FIND: Duration = Duration::from_millis(3000);
/// For a code to arrive.
const CODE: Duration = Duration::from_secs(30);

impl Exec<'_> {
    /// An item of AssistiveTouch's menu can bring up what no tap in an app does.
    fn menu_may_open(&self, t: &Target) {
        if t.text.as_deref().is_some_and(|t| ["Notification Center", "App Switcher", "Device", "More"].contains(&t)) {
            self.u.has_brought(true);
        }
    }

    pub(super) fn run_one(&mut self, a: &Action) -> Result<()> {
        let most = a.timeout_ms.map(Duration::from_millis);
        let find = most.unwrap_or(FIND);
        match &a.what {
            Do::Tap { target, count } => {
                let s = self.arrive(target, find)?;
                let n = count.unwrap_or(1);
                let before = self.last.clone();
                self.press_at(s, false, move |h, p| h.tap(p, n))?;
                self.menu_may_open(target);
                self.hit_the_app(s, before)?;
                self.pressed_outward(target.text.as_deref());
                self.label = Some(target.text.clone().unwrap_or_default());
                Ok(())
            }
            Do::DoubleTap { target } => {
                let s = self.arrive(target, find)?;
                let before = self.last.clone();
                self.press_at(s, false, |h, p| h.tap(p, 2))?;
                self.menu_may_open(target);
                self.hit_the_app(s, before)?;
                self.pressed_outward(target.text.as_deref());
                Ok(())
            }
            Do::LongPress { target, ms } => {
                let s = self.arrive(target, find)?;
                let hold = Duration::from_millis(ms.unwrap_or(800).min(9000));
                let before = self.last.clone();
                self.press_at(s, true, move |h, p| h.long_press(p, hold))?;
                self.hit_the_app(s, before)
            }
            Do::Press { target } => {
                let s = self.arrive(target, find)?;
                self.finger_from(s.point(), s.size)?;
                self.holding = true;
                self.u.holds(Some(s.point()));
                self.press_at(s, false, |h, p| h.press(p))
            }
            Do::Move { target, confirm } => {
                let s = self.locate(target, find, false)?;
                // here and not at `release`: a finger that is not let go lifts by itself after a while
                if let Some(f) = self.u.held() {
                    // and no finger can stay down until the user has answered
                    let aside = move_safe(f, s.point(), s.size, false).map_err(|e| if *confirm { Error { detail: "Nothing was sent: over the end of a row the user is asked first, and no finger can wait for that. Use `swipe` or `drag` with `confirm: true`".into(), ..e } } else { e })?;
                    if aside {
                        self.u.went_aside();
                    }
                }
                self.input_at(s, false, |h, p| h.point(p))
            }
            Do::Done => {
                self.core.approvals.task_is_over(self.ask.client.id, &self.u.udid);
                self.hands.release_all();
                self.holding = false;
                self.u.holds(None);
                self.u.awake.hand_back(self.ask.client.id);
                Ok(())
            }
            Do::Release => {
                // where it came down the user was asked, if that was due
                let here = self.path.at().zip(self.last.as_ref()).map(|(p, f)| Spot { p, size: size_of(f) }.point());
                let from = self.u.held().map(|f| f.from);
                let back = from.zip(here).is_some_and(|(a, b)| (a.0 - b.0).abs() < 0.02 && (a.1 - b.1).abs() < 0.01);
                self.touch = if back { Touch::None } else { Touch::Lift };
                let r = self.input(false, |h| h.release());
                if let (Err(e), Some(p)) = (&r, from)
                    && e.code == Code::NotPermitted
                {
                    // the finger is let go of whatever happens, so not over what the user wasn't asked about
                    let _ = self.only_point(p);
                }
                r?;
                self.holding = false;
                self.u.holds(None);
                Ok(())
            }
            Do::Drag { from, to, hold_ms, ms, via, lift, after_tap, confirm } => {
                let w = Way { hold: Duration::from_millis(*hold_ms), took: ms.map(Duration::from_millis), via, lift: *lift, after_tap: *after_tap, confirm: *confirm };
                self.drag(from, to, w, find)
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
                // a detour is there only where the finger's way can't be trusted anyway
                let way = if aside && way.len() == 2 { dipped(a, b, size) } else { way };
                self.row_ends(Spot { p: px(a), size }, &[a, b], *confirm, false)?;
                self.input(true, move |h| h.drag(&way, Duration::ZERO, ASIDE_LEAST, Duration::ZERO))?;
                if aside && s.is_some() { self.after_a_swipe(&before, px(a)) } else { Ok(()) }
            }
            Do::Scroll { direction, amount, at } => {
                let s = match at {
                    Some(t) => Some(self.locate(t, find, false)?),
                    None => None,
                };
                match self.scroll(*direction, amount.unwrap_or(0.7) as f64, s, EXACT)? {
                    Moved::No => {
                        self.stood.push(self.step);
                        self.notes.push("Nothing moved: the list is at its end".into())
                    }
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
                let key = plan::Key::of(&k);
                if key.spotlight() {
                    (self.may_open, self.opens) = (true, Opens::Key);
                }
                let homewards = n == 1 && key.home();
                let swap = self.u.host.swapped(&self.u.udid);
                if homewards && swap.is_some() {
                    // it can lead to Spotlight, with the user's searches on it. This way goes on from there
                    return self.home();
                }
                if swap.is_none() && key.commands() {
                    let known_home = lock(&self.u.home).as_ref().is_some_and(|h| !h.is_empty()) || lock(&self.u.home_look).is_some();
                    if homewards && known_home {
                        return self.find_swap();
                    }
                    self.notes.push("Not sure that this shortcut arrived as meant: this iPhone may have Ctrl and Cmd swapped. To find out, press Cmd+H twice, each time from an app where no text field is active".into());
                }
                if !crate::pass::presses_return(&k) {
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
            Do::OpenApp { name, fresh } => {
                self.open_app(name, *fresh)?;
                self.notes.extend(self.core.notes_of(self.ask.client.id, self.u, name));
                Ok(())
            }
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
            Do::Assert { text, gone, image, any, region, same_as, ignore, most, .. } => {
                if let Some(file) = same_as {
                    self.same_as(file, Leave { region: *region, ignore, most: most.unwrap_or(0.0) })?;
                    if text.is_none() && gone.is_none() && image.is_none() && any.is_empty() {
                        return Ok(());
                    }
                }
                self.assert(&a.what)
            }
            Do::Screenshot { save_to: Some(to) } => self.save(to),
            Do::Screenshot { save_to: None } => {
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
                if mode == KeyboardMode::Detach && let Some(other) = self.core.listens_too(self.u) {
                    return Err(Error::new(Code::NotPermitted, format!("Nothing was sent: this PC has one keyboard for all iPhones, and detaching it would take it away from '{other}' too. It works when only one iPhone is connected")));
                }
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
            Do::Answer { text, confirm } => {
                self.answer(text, *confirm, find)?;
                self.pressed_outward(Some(text));
                Ok(())
            }
            Do::CloseApp { name } => self.close_app(name),
            // the first of several in a row asks for all
            Do::AskUser { .. } => if self.wishes.is_empty() { Ok(()) } else { self.ask_for_task() },
            Do::Run { .. } | Do::Pause | Do::Skip => Err(todo::not_built(&a.what)),
        }
    }

    /// Whether a finger can bring up Spotlight or the app switcher: on the Home Screen by a pull down or by anything that
    /// is no app, and from the bottom edge everywhere.
    fn leads_away(&mut self, a: &Do) -> Result<bool> {
        if !plan::is_finger(a) {
            return Ok(false);
        }
        let f = match self.now() {
            // an app that hides its screen: where such a movement leads can't be seen
            Err(e) if e.code == Code::ProtectedScreen => return Ok(matches!(a, Do::Drag { .. } | Do::Swipe { .. } | Do::Press { .. })),
            r => r?,
        };
        let (map, (w, h)) = (self.map(&f), size_of(&f));
        let at = |t: &Target| t.at.map(|p| map.native(p)).map(|p| (p.0 / w as f32, p.1 / h as f32));
        if plan::from_the_edge(a, at) {
            return Ok(true);
        }
        if !self.looks_home()? {
            return Ok(false);
        }
        let icons: Vec<(String, Rect)> = self.app_grid(&f)?.into_iter().map(|(n, r)| (n, Rect::new(r.x / w as f32, r.y / h as f32, r.w / w as f32, r.h / h as f32))).collect();
        Ok(plan::leaves_home(a, &icons, at))
    }

    /// A press that sends, buys or deletes has arrived. A second one by the same words in the same app soon after is
    /// warned about, not refused.
    fn pressed_outward(&mut self, label: Option<&str>) {
        let Some(label) = label.filter(|l| outward(l)) else { return };
        let app = lock(&self.u.app).clone();
        let mut all = lock(&self.u.outward);
        all.retain(|p| p.2.elapsed() < AGAIN);
        if let Some(p) = all.iter().rev().find(|p| p.0.eq_ignore_ascii_case(label) && p.1 == app) {
            let note = format!("'{label}' was pressed here {} s before as well, and that press arrived: look that nothing was done twice", p.2.elapsed().as_secs());
            self.notes.push(note);
        }
        all.push((label.into(), app, Instant::now()));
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

    /// The log's line about the Home Screen or the next app comes later than the picture.
    fn wait_until_left(&mut self) -> Result<()> {
        let end = Instant::now() + Duration::from_secs(3);
        while self.core.barred(self.ask.client.id, self.u).is_err() && Instant::now() < end {
            self.may_go_on()?;
            self.pump(Duration::from_millis(50))?;
        }
        Ok(())
    }

    /// For the user, who reads it while it happens.
    fn log_step(&mut self, a: &Do, result: String) {
        let seen = self.open_begin && !self.u.passes_private();
        self.core.write_down(&self.ask.client.name, Some(self.u), plan::name(a).into(), self.core.typed.target(a, seen), result, self.began.elapsed());
    }

    pub(super) fn run(&mut self, actions: &[Action], skipped: &mut Vec<usize>, completed: &mut usize) -> Result<()> {
        let mut settle = true;
        self.steps = actions.len();
        let start = *completed;
        for (i, a) in actions.iter().enumerate().skip(*completed) {
            self.rest.clear();
            (self.touch, self.refused, self.under) = (Touch::None, None, None);
            self.wish = a.ask.clone().filter(|s| !s.trim().is_empty());
            (self.wish_at, self.doing, self.finger) = (plan::asks(&a.what), plan::in_words(&a.what), plan::finger(&a.what));
            let first = i == start || !matches!(actions[i - 1].what, Do::AskUser { .. });
            self.wishes = if first { actions[i..].iter().map_while(|a| plan::wish(&a.what)).collect() } else { Vec::new() };
            self.meant = match &a.what {
                Do::Tap { target, .. } | Do::DoubleTap { target } | Do::LongPress { target, .. } | Do::Press { target } => target.text.clone(),
                _ => None,
            };
            (self.sent, self.reconnected, self.proven_step, self.cut_off, self.banner, self.hidden) = (false, false, false, false, None, None);
            (self.step, self.began, self.beat) = (i, Instant::now(), Instant::now());
            if let Some((_, s)) = self.earlier.take_if(|e| e.0 <= i) {
                (self.sight, self.touched) = (s, true);
            }
            self.open_begin = !self.u.passes_private();
            // the news of the lock that this step waits out can come just now, and is no reason to end
            self.hands_off = plan::waits_for_user(&a.what);
            self.check()?;
            self.may_go_on()?;
            if let Some(l) = &self.log {
                l.step(i);
            }
            if plan::types_secret(&a.what) {
                self.secret = Some((i, self.u.typing.begins()));
            } else if self.secret.as_ref().is_some_and(|s| s.0 + 1 < i) {
                self.secret = None;
            }
            lock(&self.live.0).step(i, State::Running, false);
            // the recorder writes the phone's own video, so nothing can be left out of it
            if plan::goes_private(&a.what) && !self.u.cfg.past_home() && self.u.eyes.recording().is_some() {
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
            // only what leads away goes on while a blocked app is in front
            self.leaving = matches!(a.what, Do::Home | Do::OpenApp { .. } | Do::CloseApp { .. } | Do::AppSwitcher);
            if !self.leaving {
                self.core.barred(self.ask.client.id, self.u)?;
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
                    self.log_step(&a.what, "skipped".into());
                    skipped.push(i);
                    *completed += 1;
                    continue;
                }
            // by the end of the step another app can be in front, and that one decides nothing about this picture
            let ours = debug::on() && debug::may_show(lock(&self.u.app).as_deref()) && !self.u.spotlight.load(Relaxed);
            self.before = if ours { self.u.eyes.latest() } else { None };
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
            let masked = self.u.masked();
            // unlocking is no part of the step
            self.sent = false;
            lock(&self.live.0).step(i, State::Running, false);
            let shut = (self.u.private.load(SeqCst), self.u.switcher.load(SeqCst));
            // refused during a recording: then nothing private comes, and none is noted, as a short recording would be hidden whole
            let may = self.while_recording(&a.what);
            // what brings such a screen up on the way, as `home` or `open_app`, says so itself
            if may.is_ok() && (matches!(a.what, Do::Spotlight) || matches!(a.what, Do::Key { .. }) && plan::goes_private(&a.what) || self.u.cfg.past_home() && self.u.eyes.recording().is_some() && self.leads_away(&a.what)?) {
                self.u.mask();
            }
            let r = may.and_then(|()| match (&a.until, &a.expect) {
                (Some(c), _) if plan::repeats(&a.what) => self.run_until(a, c),
                (_, Some(c)) => self.run_proved(a, c),
                _ => self.run_marked(a),
            });
            // whatever the step made of it: a refusal is a refusal
            let r = self.refused.take().map_or(r, Err);
            if r.is_err() && !self.sent {
                // nothing went out, so what the step was about to open is not there
                if !shut.0 {
                    self.u.private.store(false, SeqCst);
                }
                if !shut.1 {
                    self.u.switcher.store(false, SeqCst);
                }
            }
            if !self.sent && !masked {
                // refused before anything went out: the screen is the one it was
                self.u.unmask();
            }
            self.drop_unproven();
            if self.under.take().is_some() && r.is_ok() && self.sent {
                self.notes.push(format!("Action {i}: not sure that it reached the app: something that looks like AssistiveTouch's floating button lies over that place. Look at the screen"));
            }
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
                    self.log_step(&a.what, "skipped".into());
                    skipped.push(i);
                    *completed += 1;
                    settle = true;
                    continue;
                }
                r => r.inspect_err(|e| self.report(plan::name(&a.what), e)).map_err(|e| self.with_question(e))?,
            }
            // a blocked app that this tap opened has to be known before anything else goes out, or a picture of it
            if let Some(m) = self.launched.take() {
                self.u.front.any_since(&m, Duration::from_secs(2), self.ask.cancelled);
            }
            if self.leaving {
                self.wait_until_left()?;
            }
            self.log_step(&a.what, if self.proven_step { "done and proven" } else { "done" }.into());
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
        let mut may_come = None;
        // an input after that tap, whose own effect nobody has judged yet: whoever sent it has the answer to the tap
        let newer = self.may_come.is_some() && self.acted.is_some();
        if self.touched && !self.holding {
            // where it comes from isn't known the first time
            if lock(&self.u.parked).is_none() {
                self.settle()?;
            }
            // what the last tap left open stays so, whatever the pointer does
            may_come = self.may_come.take();
            let t = Instant::now();
            // a pointer in the way is no reason to fail a batch that is done
            let from_nowhere = self.park_known().unwrap_or_default();
            self.clock.input += t.elapsed();
            if let Some(f) = from_nowhere {
                // settled once it has been seen to move
                (self.acted, self.cause) = (Some((f, t)), Cause::Other);
            }
        }
        self.settle()?;
        let below = self.look_below();
        // the next call looks at once, and has to see what comes until then
        if let (Some((at, since, place)), Some(f)) = (self.may_come.take().or(may_come), self.last.clone()) {
            if (place || below) && !newer {
                self.notes.push(see::COMING.into());
            }
            *lock(&self.u.coming) = Some(crate::unit::Coming { base: f, at, until: since + self.pace.late });
        }
        Ok(())
    }
}

impl Core {
    /// The number of the newest notification. Refused before anything is sent if the phone shares none, or if two apps have
    /// the name that a step waits for.
    fn heard(&self, client: u64, u: &Unit, actions: &[Action], cancelled: &dyn Fn() -> bool) -> Result<u64> {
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
            if let Do::WaitFor { notification: Some(app), .. } = &a.what {
                self.app_refused(client, u, app)?;
            }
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
            // the steps were seen, planned and allowed on that one
            if a.phone.is_some() && self.choose(ask.client.id, a.phone.as_deref())?.udid != r.udid {
                return Err(Error::new(Code::BadRequest, format!("This batch was begun on '{}', and it can only go on there. Nothing was sent. For another iPhone send its steps as a new batch", self.unit(&r.udid).called())));
            }
            a.phone = Some(r.udid.clone());
        }
        // a step that is left out is still in the list, and its own list was checked when it came
        plan::validate(&a.actions)?;
        if a.region.is_some_and(|r| !plan::is_region(r)) || a.region.is_some() && matches!(a.observe, Some(Observe::Changes | Observe::Elements | Observe::None)) {
            return Err(Error::new(Code::BadRequest, "`region` is [x, y, width, height] in pixels of the last image, and goes with `image`, `small` or `text`"));
        }
        let u = self.choose(ask.client.id, a.phone.as_deref())?;
        if let [Action { what: Do::Done, .. }] = &a.actions[..] {
            // always, also when the phone is off or control is paused: a refusal would only be tried again
            self.approvals.task_is_over(ask.client.id, &u.udid);
            u.give_up(ask.client.id);
            return Answer::json(&BatchResult { ok: true, completed: 1, ms: ask.at.elapsed().as_secs_f32() * 1000.0, ..Default::default() });
        }
        if u.is_paused() {
            return Err(u.pause_said());
        }
        let default = self.memory(ask.client.id, |m| m.default_view);
        // the text that was asked for is the answer; an error still brings the default view
        let reads = matches!(a.actions.last(), Some(Action { what: Do::Read { .. }, .. }));
        let observe = a.observe.unwrap_or(if reads { Observe::None } else { default });
        let _lease = u.take(ask.client, !matches!(observe, Observe::Image | Observe::Changes), &self.trace)?;
        // nobody looks at a locked phone that its user is about to unlock
        let waits = a.actions.get(rest.as_ref().map_or(0, |r| r.from)).is_some_and(|a| plan::waits_for_user(&a.what));
        u.awake.used_by(ask.client.id, !waits && a.actions.iter().any(|a| plan::sends(&a.what)));
        self.poke();
        let _turn = u.my_turn(ask.cancelled)?;
        let anew = self.came_back(&u, ask.cancelled);
        self.tell_allowed(ask.client.id, &u);
        let hands = if waits { u.hands()? } else { self.input_ready(&u)? };
        // it would be dragged along to wherever the next tap goes
        let down = u.held().is_some();
        if let Some(i) = a.actions.iter().position(|a| !plan::looks_only(&a.what)).filter(|&i| down && !matches!(a.actions[i].what, Do::Move { .. } | Do::Release)) {
            return Err(Error::new(Code::BadRequest, format!("Action {i}: a finger is down since `press` in the call before. `move` it or `release` it first. Nothing was sent")));
        }
        if waits { u.wake()? } else { u.until_open(ask.cancelled)? }
        if self.cfg.blocked.in_force() {
            // lines only tell what comes after they are asked for
            u.front.start(Some(u.clone()));
        }
        self.typed_by(ask.client.id, &a.actions);
        let listens = a.actions.iter().any(|a| matches!(a.what, Do::WaitFor { notification: Some(_), .. }));
        let told = if listens { self.heard(ask.client.id, &u, &a.actions, ask.cancelled)? } else { 0 };
        if rest.is_none() {
            self.runs.again(ask.client, &u.udid, &a.actions)?;
        }
        if !waits {
            u.picture(ask.cancelled)?;
        }
        let log = match &a.log {
            Some(w) => {
                // late lines of a secret that a batch before this one has typed
                while u.typing.is_on() {
                    if u.is_paused() {
                        return Err(u.pause_said());
                    }
                    if (ask.cancelled)() || self.stopping.load(Relaxed) {
                        return Err(Error::new(Code::Cancelled, "Cancelled before it started"));
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                let secret = |a: &Action| match &a.what {
                    Do::Type { text, sensitive: true, .. } if !text.is_empty() => Some(text.clone()),
                    _ => None,
                };
                Some(crate::services::logs::step_log(&u, w, a.actions.iter().filter_map(secret).collect())?)
            }
            None => None,
        };

        let t = Instant::now();
        let sight = self.sight(ask.client.id, &u.udid, |s| s.clone());
        let live = self.runs.start(ask.client, &u.udid, &a.actions, rest.as_ref().map(|r| r.states.clone()), rest.as_ref().map_or(sight, |r| r.sight.clone()));
        let id = lock(&live.0).id.clone();
        let from = rest.as_ref().map_or(0, |r| r.from);
        // a tap or a scroll finds out by itself that the place has changed; a look would take the old page for the new one
        if a.actions.get(from).is_some_and(|s| plan::looks_only(&s.what) || matches!(s.what, Do::Read { .. })) {
            u.let_it_come(ask.cancelled);
        } else {
            lock(&u.coming).take();
        }
        let mut x = Exec::new(self, &u, ask, hands, live);
        (x.told, x.holding, x.log) = (told, down, log);
        let (mut skipped, mut completed) = (Vec::new(), 0);
        if let Some(r) = rest {
            r.begins();
            completed = r.from;
            skipped = r.states.iter().take(r.from).enumerate().filter(|s| s.1.0 == State::Skipped).map(|s| s.0).collect();
            if r.new == 0 {
                x.sight = r.sight.clone();
            }
            x.touched = r.asked;
            x.earlier = Some((r.from + r.new.max(1), r.sight));
        }
        let began = completed;
        self.typed.note_all(&a.actions);
        if let Some(at) = anew.filter(|_| !waits && !down && a.actions.iter().any(|a| plan::sends(&a.what))) {
            // the pointer of a new connection sleeps, and a tap before it woke goes nowhere
            // what goes wrong here the first step finds as well
            if x.see_pointer(Instant::now() + self.cfg.pace.reconnect).unwrap_or(false) {
                *lock(&u.roused) = Some(at);
            }
        }
        let mut r = x.run(&a.actions, &mut skipped, &mut completed);
        // what is done from here on, such as leaving Spotlight, is no part of the step that was asked about
        (x.refused, x.wish, x.touch) = (None, None, Touch::None);
        let index = completed.min(a.actions.len() - 1);
        if let (Err(e), Some(step)) = (&r, a.actions.get(completed)) {
            let sent = if x.sent { ", part of it was sent" } else { "" };
            x.log_step(&step.what, format!("{}{sent}", crate::logbook::failed(e)));
        }
        if r.is_ok() {
            r = match x.finish() {
                // what was asked for is done; the end of the list has no action to blame
                Err(e) if !matches!(e.code, Code::ProtectedScreen) => Err(e),
                _ => Ok(()),
            };
        }
        // it failed before the pointer was parked
        x.look_below();
        // whatever went wrong, that it is locked is the reason, and the error may quote its screen
        let user_only = |i: usize| a.actions.get(i).is_some_and(|a| plan::waits_for_user(&a.what));
        let own_reason = |c: Code| matches!(c, Code::Cancelled | Code::ControlPaused | Code::CaptureLost | Code::PictureStalled);
        if let Err(e) = &r
            && !own_reason(e.code)
            && !user_only(index)
            && let Err(l) = u.is_open()
        {
            r = Err(l);
        }
        // a wait that goes on in the next call: there is nothing to see yet
        let later = x.cut_off && r.as_ref().is_err_and(|e| e.code == Code::WaitTimeout);
        // it ended with the phone in the user's hand, or still locked: nothing goes to it, and nothing of it is shown
        let theirs = r.is_err() && user_only(index);
        let mut failed = r.err().map(|error| {
            x.hands.release_all();
            x.holding = false;
            u.holds(None);
            let mut error = error;
            if error.code == Code::Cancelled && (self.stopping.load(Relaxed) || self.finishing.load(Relaxed)) {
                error.retryable = false;
                let part = if x.sent { ", and part of the next one may have been" } else { "" };
                error.detail += &format!(". {completed} of {} steps were done{part}", a.actions.len());
            // these say themselves what to do
            } else if matches!(error.code, Code::NotConfirmed) || later || theirs {
                error.retryable = later && !x.sent;
            } else if matches!(error.code, Code::NeedsApproval | Code::Declined) {
                if !x.rest.is_empty() {
                    error.detail += ". What stands in the field was typed; only Return is left, and what comes after it";
                }
            } else if completed > 0 && x.touched {
                // the whole batch again would tap Send again
                error.retryable = false;
                let which = if completed == 1 { "step 1".into() } else { format!("steps 1 to {completed}") };
                error.detail += &format!(". The steps before it were done ({which}): look first, and don't send them again");
            } else if x.sent && plan::may_be_half_done(&a.actions[index].what) {
                error.retryable = false;
                error.detail += ". Part of it may have been done: look before you send it again";
            }
            if error.code == Code::NeedsApproval && !x.rest.is_empty() {
                lock(&x.live.0).becomes(index, std::mem::take(&mut x.rest));
                x.sent = false;
            }
            lock(&x.live.0).asked = error.code == Code::NeedsApproval;
            lock(&x.live.0).step(index, State::Failed, x.sent);
            Failed { index, sent: x.sent, error }
        });
        // the same step, and nothing changed, as the time before
        let stuck = failed.as_ref().filter(|f| matches!(f.error.code, Code::TargetNotFound | Code::AmbiguousTarget | Code::AssertFailed | Code::NotConfirmed)).map(|f| f.index);
        // only a step that is one input can be judged by it: others send some that change nothing on their way
        let one = |i: &usize| matches!(a.actions.get(*i).map(|a| &a.what), Some(Do::Tap { .. } | Do::DoubleTap { .. } | Do::LongPress { .. } | Do::Key { .. } | Do::Swipe { .. }));
        let mut nothing: Vec<usize> = x.idle.iter().copied().filter(one).chain(x.stood.iter().copied()).collect();
        nothing.sort_unstable();
        let dud = stuck.or_else(|| nothing.last().copied()).and_then(|i| a.actions.get(i)).map(|a| (u.udid.clone(), a.what.clone()));
        let twice_here = nothing.len() > 1 && nothing.iter().rev().take(2).filter_map(|&i| a.actions.get(i)).all(|s| dud.as_ref().is_some_and(|d| d.1 == s.what));
        let before = self.memory(ask.client.id, |m| {
            // a batch that only looked says nothing about it
            if dud.is_some() || x.touched { std::mem::replace(&mut m.dud, dud.clone()) } else { None }
        });
        if let Some(d) = &dud
            && (before.as_ref() == Some(d) || twice_here)
        {
            let way = Exec::another_way(&d.1);
            match failed.as_mut() {
                Some(f) if stuck.is_some() => f.error.next = Some(if f.sent { format!("look with `screen` first, as it was sent. {way}") } else { way }),
                // said on the line that is there already
                _ => match x.notes.iter_mut().rev().find(|n| n.starts_with("Nothing moved:")).filter(|_| matches!(d.1, Do::Scroll { .. })) {
                    Some(n) => *n = format!("{n}. {way}"),
                    None => x.notes.push(way),
                },
            }
        }
        // two taps on different things, one after the other, that nothing answered
        let taps: Vec<_> = x.silent.iter().filter(|i| one(i)).filter_map(|&i| a.actions.get(i)).map(|a| (u.udid.clone(), a.what.clone())).collect();
        let answered = x.touched && nothing.is_empty() && stuck.is_none();
        let earlier = self.memory(ask.client.id, |m| {
            let had = m.silent.clone();
            if let Some(t) = taps.last() {
                m.silent = Some(t.clone());
            } else if answered {
                m.silent = None;
            }
            had
        });
        let mut seen = earlier.iter().filter(|e| e.0 == u.udid).chain(&taps);
        if let Some(first) = seen.next()
            && !taps.is_empty()
            && seen.any(|t| t.1 != first.1)
        {
            x.notes.push(UNSEEN.into());
        }
        // a step alone is as easily sent again. What was planned before the user had the phone is planned anew
        let resume = failed.as_ref().filter(|f| (f.index + 1 < a.actions.len() || f.error.code == Code::NeedsApproval) && !(theirs && f.error.code == Code::Interrupted)).map(|_| id);
        // it stands and waits for the user's yes, or got a no: nothing more is pressed, not even Home
        let asked = failed.as_ref().is_some_and(|f| matches!(f.error.code, Code::NeedsApproval | Code::Declined));
        let clean = theirs || if asked { !u.private.load(SeqCst) } else { x.leave_spotlight() };
        x.notes.extend(self.recording_news(ask, &u));
        if !u.may_record() && u.eyes.recording().is_some() {
            x.notes.push("The recording stands still: Spotlight or the app switcher may show. `home` or `open_app` lets it go on".into());
        }
        if !clean && !u.switcher.load(SeqCst) && !u.spotlight.load(Relaxed) {
            // the next batch has to know, too
            u.spotlight_opens();
        }
        let unsure = x.unsure.take().filter(|_| failed.is_none() && clean);
        if let Some(name) = &unsure {
            x.not_sure(true, name);
        }
        // after an error the agent needs to see where it stands, whatever it asked for
        let trouble = failed.is_some() || unsure.is_some() || x.unsure_home;
        // also where the picture goes whole this time, the next answer is told against it
        if observe == Observe::Changes {
            self.sight(ask.client.id, &u.udid, |s| s.wants_changes = true);
        }
        let kind = match (observe, default) {
            (Observe::Changes, _) if trouble => Observe::Image,
            (Observe::None, Observe::None) if trouble => Observe::Image,
            (Observe::None, d) if trouble => d,
            (o, _) => o,
        };
        let gone = later || theirs || failed.as_ref().is_some_and(|f| matches!(f.error.code, Code::Cancelled | Code::CaptureLost | Code::PictureStalled));
        let mut images = std::mem::take(&mut x.images);
        let mut view = None;
        if x.left_open {
            x.notes.push("Spotlight is left open. Only its upper part is shown, as further down it has private things".into());
        } else if !gone && !clean {
            x.notes.push(if u.switcher.load(SeqCst) { "No image: the app switcher may still be open, and it shows the user's other apps" } else { "No image: Spotlight may still be open, and it shows private suggestions" }.into());
        } else if !gone && kind != Observe::None {
            let v = Instant::now();
            let text = matches!(kind, Observe::Text | Observe::Elements) && a.observe.is_none();
            // after an error a small or partial view may leave out what went wrong
            let kind = if failed.is_some() && matches!(kind, Observe::Small | Observe::Changes) { Observe::Image } else { kind };
            let part = if u.spotlight.load(Relaxed) && u.eyes.state() != VideoState::Black { x.whether_it_opened().and_then(|(f, p)| Ok(Some((p, u.presentable(f)?)))) } else { Ok(None) };
            // Spotlight's own part is all there is of it
            let whole = matches!(part, Ok(None | Some((Part::All, _))));
            match part {
                Ok(None | Some((Part::All, _))) => match self.observe(ask, &u, kind, trouble || a.force, text, a.region.filter(|_| failed.is_none())) {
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
            // and it needs the picture, as errors speak of places in it
            if trouble
                && whole
                && kind != Observe::Image
                && let Some(view) = &mut view
                && let Ok((shown, Some(image))) = self.observe(ask, &u, Observe::Image, true, false, None)
            {
                view.frame_id = shown.frame_id;
                images.push(image);
            }
            let d = self.trace.since(Stage::View, v);
            if kind == Observe::Image { x.clock.encode += d } else { x.clock.vision += d }
        }
        // in this call, and only if it came to that
        let secret = a.actions.iter().enumerate().skip(began).position(|(i, a)| i <= index && plan::types_secret(&a.what)).map(|i| i + began);
        // late lines take a moment, which nobody waits for once it was stopped
        let mut log = x.log.take().filter(|_| !gone).map(|l| {
            let mut l = l.finish();
            match self.hidden_apps(ask.client.id, &u) {
                Ok(h) => l.lines.retain(|x| !h.process(&x.process) && !h.says(&x.text)),
                Err(_) => l.lines.clear(),
            }
            crate::services::logs::step_lines(l, secret)
        }).unwrap_or_default();
        // a blocked app is in front: nothing of its screen goes with the answer
        if let Err(e) = self.barred(ask.client.id, &u) {
            images.clear();
            view = None;
            x.checks = Default::default();
            x.reads.clear();
            log.clear();
            if !theirs {
                x.notes = vec![e.detail.clone()];
                if let Some(f) = failed.as_mut().filter(|f| !own_reason(f.error.code)) {
                    f.error = e;
                }
            }
            self.sight(ask.client.id, &u.udid, |s| *s = Default::default());
        }
        // the last word: it may have locked while the answer was made, or by its last step
        let moves = std::cell::Cell::new(false);
        // the newest picture that any of it was made from
        let shown = view.as_ref().and_then(|v| u.eyes.recent(v.frame_id).or_else(|| u.eyes.latest())).or_else(|| x.last.clone());
        let still = || u.last_look(shown.as_ref(), ask.cancelled).map(|m| moves.set(m)).and_then(|()| u.is_open_now()).and_then(|()| if u.awake.left() == x.left_then { Ok(()) } else { Err(u.why_shut(crate::awake::refused(crate::awake::Phone::Unknown))) });
        let mut withheld = false;
        if theirs {
            withheld = true;
            if u.awake.left() != x.left_then {
                x.reads.clear();
                x.checks = Default::default();
            }
            self.sight(ask.client.id, &u.udid, |s| *s = Default::default());
        } else if let Err(e) = still() {
            withheld = true;
            log.clear();
            images.clear();
            // whether an `only_if` held says something of a screen
            skipped.clear();
            view = None;
            // read from a picture that came before the news of it, too
            x.reads.clear();
            x.checks = Default::default();
            x.notes = vec![e.detail.clone()];
            // the step that found the same thing says more about it, and quotes nothing
            let known = |c: Code| c == Code::ProtectedScreen && e.code == c;
            if let Some(f) = failed.as_mut().filter(|f| !own_reason(f.error.code) && !known(f.error.code) && !matches!(f.error.code, Code::PhoneLocked | Code::LockUnknown) && !user_only(f.index)) {
                f.error = Error { retryable: false, ..e };
            }
            self.sight(ask.client.id, &u.udid, |s| *s = Default::default());
        }
        // an error that stays quotes nothing of what the picture may not show
        if withheld && let Some(f) = failed.as_mut() {
            f.error.closest.clear();
        }
        if !withheld && let Some(f) = &x.last {
            u.awake.showed(f);
        }
        if !withheld && moves.get() {
            x.notes.push(crate::covers::MOVES.into());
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
            front: if clean && !gone && !withheld && lock(&u.app).is_some() { self.name_in_front(&u) } else { None },
            notes: std::mem::take(&mut x.notes),
            reads: std::mem::take(&mut x.reads),
            checks: std::mem::take(&mut x.checks),
            log,
            resume,
            ..BatchResult::default()
        };
        self.trace.since(Stage::Batch, t);
        x.live.end((ask.cancelled)());
        Ok(Answer { images, ..Answer::json(&body)? })
    }
}
