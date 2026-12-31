//! Keys, gestures and the AssistiveTouch menu for what belongs to iOS.

use super::*;

/// Names on the way through the AssistiveTouch menu.
fn menu_path(item: SystemMenu) -> &'static [&'static str] {
    use SystemMenu::*;
    match item {
        ControlCenter => &["Control Center"],
        NotificationCenter => &["Notification Center"],
        LockScreen => &["Device", "Lock Screen"],
        Rotate => &["Device", "Rotate Screen"],
        VolumeUp => &["Device", "Volume Up"],
        VolumeDown => &["Device", "Volume Down"],
        Mute => &["Device", "Mute"],
        Shake => &["Device", "More", "Shake"],
        Screenshot => &["Device", "More", "Screenshot"],
        AppSwitcher => &["Device", "More", "App Switcher"],
    }
}

/// A light disc in the middle of something darker, as `vision::find_assistive_button` looks for.
pub(super) fn like_button(p: &phone::Planes, r: &Rect) -> bool {
    let ((cx, cy), half) = (r.center(), r.w.min(r.h) / 2.0);
    // the mean luma of a ring, sampled in 32 directions
    let ring = |at: f32| {
        let v: Vec<f32> = (0..32)
            .filter_map(|i| {
                let t = i as f32 * std::f32::consts::TAU / 32.0;
                let (x, y) = (cx + t.cos() * half * at, cy + t.sin() * half * at);
                (x >= 0.0 && y >= 0.0 && x < p.width as f32 && y < p.height as f32).then(|| p.y.get(y as usize * p.stride_y + x as usize).map(|v| *v as f32)).flatten()
            })
            .collect();
        v.iter().sum::<f32>() / v.len().max(1) as f32
    };
    ring(0.15) - ring(0.75) > 40.0
}

/// Where the button can hang: it goes to a side of the screen by itself. Its own width, its distance from there and some room.
fn at_a_side(s: Spot, pt: f32) -> bool {
    s.p.0.min(s.size.0 as f32 - s.p.0) < 80.0 * pt
}

/// How long Cmd+H may take before it counts as the wrong chord. On a phone Home was seen at most 2.4 s after it.
const LEADS_HOME: Duration = Duration::from_millis(3500);

impl Exec<'_> {
    /// A system function, which iPhones answer in different ways. The hands can't see whether one worked, so this
    /// looks, and asks for the next way until the screen answers. False: it never did.
    pub(super) fn system_key(&mut self, name: &'static str, f: impl Fn(&dyn Hands) -> Result<()> + Send + Copy) -> Result<bool> {
        let (mut tries, mut silent, mut forgot) = (0, 0, false);
        loop {
            self.settle()?;
            let before = self.now().ok().or_else(|| self.last.clone());
            if name == "home" {
                debug::follow(&self.u.eyes, before.as_ref(), self.hands.way("home"), tries);
            }
            let pressed = Instant::now();
            let r = self.input(true, f);
            if r.is_ok() || self.sent {
                self.app(None);
            }
            r?;
            let finger = name == "home" && self.hands.way("home") == phone::Way::Gesture;
            // the picture of when the call began: a long gesture shows its effect before it returns
            let end = if finger { pressed + FINGER_HOME } else { Instant::now() + self.pace.system };
            let mut sure = false;
            loop {
                // the badge of an icon or a clock is no answer. These three change the whole screen, so a part that loads
                // just then isn't one either
                let whole = matches!(name, "home" | "spotlight" | "app_switcher");
                let same = |now: &Option<Frame>| matches!((&before, now), (Some(a), Some(b)) if vision::still(Thumb::of(&**a), Thumb::of(&**b)) || whole && share(a, b) < 0.1);
                if !same(&self.last) {
                    if name == "home" {
                        // a swipe moves the icons of a Home Screen too, which then fall back: that led nowhere, and taken
                        // for an answer it would be saved as this phone's way. On the way they hold still for a moment
                        while finger && pressed.elapsed() < FINGER_HOME {
                            self.pump(Duration::from_millis(50))?;
                        }
                        self.settle_for(self.pace.launch)?;
                        if same(&self.last) {
                            break;
                        }
                    }
                    lock(&self.u.proven).insert(name);
                    if tries > 0 || forgot {
                        // whether it led to the right place is for `keep_way`
                        let was = match &before {
                            Some(f) => self.app_grid(f)?,
                            None => Vec::new(),
                        };
                        self.hunches.retain(|h| h.0 != name);
                        self.hunches.push((name, was));
                    }
                    return Ok(true);
                }
                if sure {
                    break;
                }
                if Instant::now() >= end {
                    sure = true;
                    match self.now() {
                        Err(e) if e.code != Code::ProtectedScreen => return Err(e),
                        _ => continue,
                    }
                }
                self.pump(end.saturating_duration_since(Instant::now()))?;
            }
            // a way that worked before is not at fault, but one that isn't the usual one gets only a second chance
            if lock(&self.u.proven).contains(name) {
                silent += 1;
                if self.hands.way(name) == phone::Way::First || name == "home" && self.looks_home()? {
                    return Ok(false);
                }
                if silent >= 2 {
                    self.drop_way(name);
                    forgot = true;
                }
                continue;
            }
            if !self.hands.next_way() {
                return Ok(false);
            }
            if name == "home" && self.hands.way("home") == phone::Way::Gesture {
                // on a Home Screen no key does anything either, and Spotlight and back tells more than a finger
                let out = self.u.key_home.load(Relaxed)
                    || !self.detour
                        && match &before {
                            Some(f) => !self.app_grid(f)?.is_empty(),
                            None => false,
                        };
                if out {
                    self.hands.forget_way("home");
                    return Ok(false);
                }
            }
            tries += 1;
        }
    }

    /// The function called last is proven to have led where it should, from somewhere else and at rest. If that took
    /// another way than before, it is saved for this phone.
    pub(super) fn keep_way(&mut self, name: &'static str) {
        let Some(i) = self.hunches.iter().position(|h| h.0 == name) else { return };
        let (_, was) = self.hunches.remove(i);
        if name == "home" && lock(&self.u.home).as_ref().is_none_or(|h| same_grid(h, &was)) {
            return self.drop_way(name);
        }
        // a finger works on every phone. It is only the way to go when the keys failed twice, and not for a moment
        if self.hands.way(name) == phone::Way::Gesture && self.u.gestures.fetch_add(1, Relaxed) == 0 {
            return self.drop_way(name);
        }
        self.u.host.learned(&self.u.udid, name);
    }

    pub(super) fn drop_way(&self, name: &str) {
        lock(&self.u.proven).remove(name);
        self.hands.forget_way(name);
    }

    /// The end of an action: another way that nothing proved by now is not used again.
    pub(super) fn drop_unproven(&mut self) {
        for (name, _) in std::mem::take(&mut self.hunches) {
            self.drop_way(name);
        }
    }

    /// The Home Screen shows, and the last press led there or left it alone.
    pub(super) fn arrived(&mut self, any: bool) -> Result<bool> {
        if any && self.hands.way("home") != phone::Way::Gesture {
            self.u.key_home.store(true, Relaxed);
        }
        self.u.switcher.store(false, SeqCst);
        self.home_proven = self.nothing_private();
        if self.home_proven {
            self.keep_way("home");
        } else {
            self.lost = true;
        }
        Ok(any)
    }

    /// By key or edge gesture where the phone has one, else through the AssistiveTouch menu.
    pub(super) fn system(&mut self, item: SystemMenu) -> Result<()> {
        if item == SystemMenu::AppSwitcher {
            return self.open_switcher();
        }
        if !matches!(item, SystemMenu::ControlCenter | SystemMenu::NotificationCenter) {
            // what it does may show in no picture, so nothing seen is no reason to do it again: mute sent twice is no mute
            return match self.input(false, move |h| h.system(item)) {
                // there is no key for it, so nothing was sent
                Err(e) if matches!(e.code, Code::NotPermitted | Code::BadRequest) => self.assistive_menu(item),
                Ok(()) => {
                    self.settle()?;
                    self.notes.push("Not sure that this had an effect: the key was sent once, and what it does may not show in the picture. Look before you send it again".into());
                    Ok(())
                }
                r => r,
            };
        }
        let key = plan::item(item);
        self.brings = Brings::Cover;
        let r = self.system_key(key, move |h| h.system(item));
        self.brings = Brings::Screen;
        match r {
            Err(e) if matches!(e.code, Code::NotPermitted | Code::BadRequest) => self.assistive_menu(item),
            Ok(false) if lock(&self.u.button).is_some() => self.assistive_menu(item),
            Ok(false) => {
                self.notes.push("Nothing on the screen answered this".into());
                Ok(())
            },
            r => r.map(drop),
        }
    }

    pub(super) fn assistive_menu(&mut self, item: SystemMenu) -> Result<()> {
        let f = self.now()?;
        let Some((r, look)) = self.find_button(&f)? else {
            return Err(Error::new(Code::TargetNotFound, "This needs the AssistiveTouch menu, and its button was not found: tap the button by its position in the image, then the item by its text"));
        };
        self.u.saw_button(r, look, size_of(&f));
        // not `input_at`: that would drag the button away
        let s = Spot::of(r, &f);
        self.reach(&[s.point()], s.size)?;
        self.basis = Some(Basis::Seen(f));
        if !self.aim(s)? {
            return Err(stale());
        }
        self.press_at(s, false, |h, p| h.tap(p, 1))?;
        for step in menu_path(item) {
            let t = Target { text: Some((*step).into()), matching: Some(TextMatch::Exact), ..Target::default() };
            let s = match self.arrive(&t, Duration::from_millis(1500)) {
                // some phones have the last items without the extra page
                Err(e) if *step == "More" && e.code == Code::TargetNotFound => continue,
                Err(e) if e.code == Code::TargetNotFound => return Err(Error::new(e.code, format!("The AssistiveTouch menu shows no '{step}'. Its items are looked for in English only: tap the right one by its position in the image"))),
                r => r?,
            };
            self.press_at(s, false, |h, p| h.tap(p, 1))?;
            self.u.has_brought(true);
        }
        Ok(())
    }

    /// AssistiveTouch's floating button in this picture, by its look, or by where it was in an earlier session.
    pub(super) fn find_button(&mut self, f: &Frame) -> Result<Option<(Rect, vision::Template)>> {
        if let Some((_, look)) = lock(&self.u.button).clone() {
            return Ok(look.find(&f.planes(), None, vision::Template::THRESHOLD).first().map(|h| (h.bounds, look)));
        }
        let Some(r) = self.kept_button(size_of(f)) else { return Ok(None) };
        // the user may have moved it since
        Ok(if like_button(&f.planes(), &r) { vision::Template::cut(&f.planes(), r).map(|t| (r, t)) } else { None })
    }

    pub(super) fn kept_button(&self, size: (u32, u32)) -> Option<Rect> {
        let ([x, y, w, h], of) = self.u.host.kept(&self.u.udid).button?;
        let (sw, sh) = (size.0 as f32, size.1 as f32);
        (of == size).then(|| Rect::new(x * sw, y * sh, w * sw, h * sh))
    }

    /// AssistiveTouch's button over this place: as it is known, or where the user has moved it since. What only looks like it is
    /// marked in `under` and not returned, as it can be a control of the app, which nobody wants dragged or refused.
    fn button_over_place(&mut self, s: Spot) -> Result<Option<(Rect, vision::Template)>> {
        self.under = None;
        let pt = self.pt(s.size);
        let known = lock(&self.u.button).as_ref().map(|b| b.0).or_else(|| self.kept_button(s.size));
        let over = |r: &Rect| r.grow(4.0 * pt).contains(s.p);
        if !known.is_some_and(|k| over(&k)) && !at_a_side(s, pt) {
            return Ok(None);
        }
        let f = self.now()?;
        if size_of(&f) != s.size {
            return Ok(None);
        }
        if let Some(b) = self.find_button(&f)?.filter(|b| over(&b.0)) {
            return Ok(Some(b));
        }
        let t = Instant::now();
        let found = vision::floating(&f.planes()).filter(|b| over(&b.bounds));
        self.clock.vision += t.elapsed();
        let Some(b) = found else { return Ok(None) };
        // of the size of the one that is known to float on this phone, and hanging at a side as that one does
        let alike = known.is_some_and(|k| (b.bounds.w / k.w - 1.0).abs() < 0.15 && (b.bounds.h / k.h - 1.0).abs() < 0.15);
        if b.sure >= 0.8 && alike && let Some(look) = vision::Template::cut(&f.planes(), b.bounds) {
            return Ok(Some((b.bounds, look)));
        }
        self.under = Some(b.bounds);
        Ok(None)
    }

    /// Whether a tap at `s` opened AssistiveTouch's menu instead of reaching the app, `before` being the screen it was meant for.
    /// Nobody can tell beforehand on every page: dark on black the button isn't seen, and it fades. So a tap where it can hang is
    /// only done once no menu has come.
    pub(super) fn hit_the_app(&mut self, s: Spot, before: Option<Frame>) -> Result<()> {
        let Some(before) = before.filter(|f| size_of(f) == s.size && (self.under.is_some() || at_a_side(s, self.pt(s.size)))) else { return Ok(()) };
        // it takes a moment to grow
        let (start, most) = (Instant::now(), Duration::from_millis(1000));
        let mut end = start + self.pace.no_reaction;
        let mut last = before.clone();
        while Instant::now() < end {
            match self.pump(Duration::from_millis(20)) {
                // the tap went out. Told as its error, the agent would tap again, on whatever came up
                Err(e) if e.code == Code::CaptureLost => {
                    self.notes.push("The picture was lost right after a tap went out, so nobody saw what it did. Look before you repeat it".into());
                    self.missed = true;
                    return Ok(());
                }
                r => r?,
            };
            // a screen that nobody may see is the next look's business, and no menu
            let Ok(f) = self.now() else { return Ok(()) };
            if f.id() == last.id() {
                continue;
            }
            let changed = share(&before, &f);
            // more than the menu covers: the app has answered
            if changed > 0.6 {
                self.under = None;
                return Ok(());
            }
            if share(&last, &f) > 0.01 {
                end = end.max(Instant::now() + Duration::from_millis(200)).min(start + most);
            }
            last = f.clone();
            let t = Instant::now();
            let panel = vision::menu_panel(&before.planes(), &f.planes());
            self.clock.vision += t.elapsed();
            if !panel {
                continue;
            }
            let Ok(lines) = self.lines(&f) else { return Ok(()) };
            if vision::assistive_menu(&before.planes(), &f.planes(), &lines).is_none() {
                continue;
            }
            // now it is proven what hangs there
            let near = Rect::new(s.p.0, s.p.1, 0.0, 0.0).grow(4.0 * self.pt(s.size));
            let button = vision::floating(&before.planes()).map(|b| b.bounds).filter(|b| !b.intersect(&near).is_empty());
            let next = match button.and_then(|b| vision::Template::cut(&before.planes(), b).map(|t| (b, t))) {
                Some((b, look)) => {
                    self.u.saw_button(b, look, s.size);
                    "close the menu with a tap beside it. The same step again then moves the button away first."
                }
                None => "close the menu with a tap beside it, and scroll until the target lies elsewhere.",
            };
            return Err(Error::new(Code::NotConfirmed, "The tap landed on AssistiveTouch's floating button, which lies over that place, and opened its menu. It did not reach the app").next(next));
        }
        // something answered, and our own pointer is nothing
        if changes(Thumb::of(&*before), &*last, &self.path).is_none_or(|v| !v.is_empty()) {
            self.under = None;
        }
        Ok(())
    }

    /// Moves the button away when it covers this place. True when it did.
    pub(super) fn clear_button(&mut self, s: Spot) -> Result<bool> {
        let Some((r, look)) = self.button_over_place(s)? else { return Ok(false) };
        let f = self.now()?;
        let (w, h) = (s.size.0 as f32, s.size.1 as f32);
        let y = if r.center().1 < h * 0.5 { h * 0.8 } else { h * 0.2 };
        let (a, b) = (Spot::of(r, &f), Spot { p: (r.center().0, y), size: s.size });
        self.reach(&[a.point(), b.point()], s.size)?;
        self.path.go(b.p);
        self.input(true, move |h| h.drag(&[a.point(), b.point()], Duration::ZERO, Duration::from_millis(350), Duration::from_millis(120)))?;
        self.settle()?;
        // it snaps to an edge by itself, so look for it again
        let f = self.now()?;
        let near = Rect::new(0.0, y - r.h, w, r.h * 2.0);
        if let Some(h) = look.find(&f.planes(), Some(near), vision::Template::THRESHOLD).first() {
            self.u.saw_button(h.bounds, look, s.size);
        } else if look.find(&f.planes(), Some(r.grow(0.5 * r.w)), vision::Template::THRESHOLD).iter().any(|h| h.bounds.contains(s.p)) {
            return Err(Error::new(Code::NotConfirmed, "AssistiveTouch's floating button lies over that place and could not be moved away, so nothing was pressed").next("scroll until the target lies elsewhere, or ask the user to move the button."));
        }
        Ok(true)
    }

    /// Whether a caret blinks: something as thin and as high as one goes and comes back. Once is not enough, as a digit of
    /// the clock changes too and our own pointer fades out. A steady one is not seen. None: too much else moved to tell.
    pub(super) fn caret(&mut self) -> Result<Option<bool>> {
        self.settle()?;
        // it is on and off for about half a second each, so in this time it has gone and come back
        const ROUND: Duration = Duration::from_millis(1300);
        let mut base = self.now()?;
        let pt = vision::point_scale(size_of(&base).0, size_of(&base).1);
        let thin = |r: &Rect| r.w <= 9.0 * pt && r.h >= 10.0 * pt && r.h <= 70.0 * pt && r.h >= 1.8 * r.w;
        let mut since = Instant::now();
        let (mut gone, mut restless, mut calm): (Option<Rect>, bool, u8) = (None, false, 0);
        let end = since + ROUND * 5;
        while Instant::now() < end {
            self.pump(Duration::from_millis(50))?;
            let f = self.now()?;
            if size_of(&f) != size_of(&base) {
                (base, since, gone, restless) = (f, Instant::now(), None, false);
                continue;
            }
            let now = vision::changed_boxes(Thumb::of(&*base), Thumb::of(&*f));
            match gone {
                Some(r) if !now.iter().any(|n| n.iou(&r.grow(4.0 * pt)) > 0.0) => {
                    debug::note("caret", json!({ "size_pt": [r.w / pt, r.h / pt] }));
                    return Ok(Some(true));
                }
                Some(_) => {}
                None => gone = now.iter().find(|r| thin(r)).copied(),
            }
            // a caret can hide in what is larger than one
            restless |= now.iter().map(Rect::area).sum::<f32>() > 0.05 * (size_of(&f).0 * size_of(&f).1) as f32;
            if since.elapsed() >= ROUND {
                // two rounds, as a picture from the middle of its fading never comes back exactly
                calm += !restless as u8;
                if calm == 2 {
                    return Ok(Some(false));
                }
                (base, since, gone, restless) = (f, Instant::now(), None, false);
            }
        }
        Ok(None)
    }

    /// Something else covers the screen of `first` by now, and stands still, caret aside. A film changes all of it as well, but
    /// goes on.
    fn another_screen(&mut self, first: &Frame) -> Result<bool> {
        let end = Instant::now() + Duration::from_millis(2000);
        let (mut base, mut since) = (self.now()?, Instant::now());
        while share(first, &base) >= 0.3 && Instant::now() < end {
            if since.elapsed() >= Duration::from_millis(500) {
                return Ok(true);
            }
            self.pump(Duration::from_millis(30))?;
            let f = self.now()?;
            if share(&base, &f) >= 0.05 {
                (base, since) = (f, Instant::now());
            }
        }
        Ok(false)
    }

    /// Cmd+H, asked for while it isn't known whether this iPhone has Ctrl and Cmd swapped: the one of the two that leads
    /// Home tells. Only when an agent asks for this shortcut, as the other one deletes backwards where a caret is. Two such
    /// calls have to agree, each beginning with the other chord.
    pub(super) fn find_swap(&mut self) -> Result<()> {
        if self.is_home()? {
            self.notes.push("Nothing was pressed: the phone is on its Home Screen, where Cmd+H does nothing".into());
            return Ok(());
        }
        // to look for a caret takes seconds, in which something else can come up
        let first = self.now()?;
        let writing = if self.u.typed.load(Relaxed) {
            Some("something was typed into this app, so a text field may be active")
        } else {
            match self.caret()? {
                Some(true) => Some("something here goes and comes back like a caret, so a text field may be active"),
                Some(false) => None,
                None => Some("not sure whether a text field is active, as the screen didn't hold still for long enough to see a caret"),
            }
        };
        if self.another_screen(&first)? {
            self.u.spotlight_opens();
            return Err(Error::new(Code::StaleFrame, "Another screen came up before anything was pressed. It may be Spotlight or something else of the user's. Nothing was sent"));
        }
        if let Some(why) = writing {
            return Err(Error::new(Code::NotPermitted, format!("Nothing was pressed: {why}. It isn't known yet whether this iPhone has Ctrl and Cmd swapped, and swapped this shortcut deletes text. Use `home` to go Home")));
        }
        // an app that Spotlight opened a few seconds ago gives way to Spotlight again, not to the Home Screen
        let (under, could) = (self.now()?, !self.spotlight_is_back()?);
        let marked = self.u.spotlight.load(Relaxed);
        let look = self.u.swap_looks.fetch_add(1, Relaxed);
        let begin = look % 2 == 1;
        self.u.private.store(true, Relaxed);
        for swapped in [begin, !begin] {
            let (host, udid) = (self.u.host.clone(), self.u.udid.clone());
            self.input(false, move |_| host.key_as(&udid, "cmd+h", swapped))?;
            let (pressed, mut last) = (Instant::now(), false);
            loop {
                self.settle_for(self.pace.launch)?;
                let home = self.is_home()?;
                if home || could && share(&under, &self.now()?) >= 0.3 && self.spotlight_is_back()? {
                    let before = lock(&self.u.swap_seen).replace(swapped);
                    debug::note("swap", json!({ "look": look, "home_as_swapped": swapped, "to_spotlight": !home, "before": before, "ms": pressed.elapsed().as_millis() as u64 }));
                    self.app(None);
                    if home {
                        let _ = self.nothing_private();
                    } else {
                        self.go_home()?;
                    }
                    if before == Some(swapped) {
                        self.u.host.set_swapped(&self.u.udid, swapped);
                        self.notes.push("It led Home, and it is known now which of Ctrl and Cmd is which on this iPhone".into());
                    } else {
                        self.notes.push("It led Home. Press it once more from an app without an active text field, and it is known which of Ctrl and Cmd is which on this iPhone".into());
                    }
                    return Ok(());
                }
                if last {
                    break;
                }
                last = pressed.elapsed() >= LEADS_HOME;
                self.pump(Duration::from_millis(50))?;
            }
        }
        let same = self.now().is_ok_and(|f| share(&under, &f) < 0.1);
        if same && !marked && self.nothing_private() {
            debug::note("swap", json!({ "screen": "the same" }));
        } else {
            // something came up that is neither the Home Screen nor known
            self.u.private.store(false, Relaxed);
            self.u.spotlight_opens();
        }
        debug::note("swap", json!({ "look": look, "home_as_swapped": null }));
        self.notes.push("Not sure that this shortcut arrived as meant: neither Cmd+H nor Ctrl+H was seen to lead to the Home Screen".into());
        Ok(())
    }
}
