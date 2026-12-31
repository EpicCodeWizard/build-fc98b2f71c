//! Spotlight, whose suggestions, messages and past searches are private: only its best result is ever read, and nothing of it
//! goes into a result.

use super::*;

/// Where Spotlight shows its best result, as fractions of the height. A guess that holds on the one phone seen.
/// Everything below it can be private, so nothing below it is read.
const TOP_HIT: (f32, f32) = (0.05, 0.32);

/// Whether an action can open a result of Spotlight. If not, it may move the results. None: neither, or it sees to it itself.
fn opens_result(what: &Do) -> Option<bool> {
    match what {
        Do::Tap { .. } | Do::DoubleTap { .. } => Some(true),
        Do::Key { keys, .. } => Some(plan::Key::of(keys).is_return()),
        // with Return in it
        Do::Type { text, submit, .. } => (*submit || text.contains(['\n', '\r'])).then_some(true),
        Do::OpenApp { .. } | Do::OpenUrl { .. } => None,
        _ => Some(false),
    }
}

impl Exec<'_> {
    /// The Home Screen or an app shows, as far as a step can tell. False: Spotlight's field is still there, so nothing is opened.
    #[must_use]
    pub(super) fn nothing_private(&self) -> bool {
        self.u.spotlight_gone(false)
    }

    /// What of this picture an answer may have. Spotlight can take most of a second to come up, and until then the screen of
    /// before proves nothing: not within the step that sent something, and in the next one only once that has had its time.
    pub(super) fn spotlight_part(&mut self, f: &Frame) -> Result<Part> {
        let rested = !self.sent && self.u.idle_for(LATE) && self.moved.elapsed() >= self.pace.launch;
        self.spotlight_rested(f, rested)
    }

    /// The picture of now, once whatever may have opened Spotlight has had its time. It can come late, and while it does the
    /// screen from before is still at rest.
    pub(super) fn whether_it_opened(&mut self) -> Result<(Frame, Part)> {
        while self.u.spotlight.load(Relaxed) && !self.u.idle_for(LATE) && self.now().is_ok_and(|f| self.u.as_before(&f)) {
            self.pump(Duration::from_millis(50))?;
        }
        let f = self.now()?;
        let p = self.spotlight_rested(&f, true)?;
        Ok((f, p))
    }

    pub(super) fn spotlight_rested(&mut self, f: &Frame, rested: bool) -> Result<Part> {
        let t = Instant::now();
        let r = self.u.spotlight_part(f, self.ask.client.id, rested);
        self.clock.vision += t.elapsed();
        r
    }

    /// Something was typed. Only if it can be read in Spotlight did it arrive there: else the user's last search may
    /// still stand in the field. A letter or two are in every screen, so it has to begin a line that was not there before,
    /// or to end one, where it was added to what stood there. The end takes more than a letter or two.
    pub(super) fn typed_in_spotlight(&mut self, text: &str) -> Result<()> {
        if !self.u.spotlight.load(Relaxed) {
            return Ok(());
        }
        self.settle()?;
        let f = self.now()?;
        let plain = crate::searching::plain;
        let word = plain(text);
        let before = match self.prior.clone() {
            Some(b) => self.all_lines(&b)?,
            None => Arc::default(),
        };
        let new = |l: &TextLine| !before.iter().any(|o| o.text == l.text && o.bounds.iou(&l.bounds) > 0.5);
        let holds = |l: &TextLine| {
            let line = plain(&l.text);
            line.starts_with(&word) || word.chars().count() >= 3 && line.ends_with(&word)
        };
        let places: Vec<Rect> = self.all_lines(&f)?.iter().filter(|l| !word.is_empty() && holds(l) && new(l)).map(|l| l.bounds).collect();
        if !places.is_empty() {
            self.u.searched_for(self.ask.client.id, f, places);
        }
        Ok(())
    }

    /// A tap or Return may have opened an app. The next step needs to know, and a screen at rest sends no second picture by
    /// itself: the pointer going out of the way makes one.
    fn look_whether_it_left(&mut self) -> Result<()> {
        if !self.u.spotlight.load(Relaxed) {
            return Ok(());
        }
        self.settle_for(self.pace.launch)?;
        self.whether_it_opened()?;
        if self.u.wants_another_look() && !self.holding {
            self.input(false, |h| h.park())?;
            self.settle()?;
            let f = self.now()?;
            self.spotlight_rested(&f, true)?;
        }
        Ok(())
    }

    /// The upper part of Spotlight as a picture whose positions can be tapped.
    pub(super) fn show_part(&mut self, f: &Frame, r: Rect) -> Result<(u32, u32)> {
        // a typed code may stand in the field
        let f = &self.u.presentable(f.clone())?;
        let (s, cut) = self.encode(|u| u.shots.zoom(f, r))?;
        self.core.remember(self.ask, self.u, f, Map::new(cut, s.width, s.height), false);
        self.images.push(crate::screen::image_of(&s));
        Ok((s.width, s.height))
    }

    /// The names of apps in rows, or none of them on a Home Screen that is known by its look.
    fn icons_of_home(&mut self, f: &Frame) -> Option<Vec<(String, Rect)>> {
        let icons = self.app_grid(f).ok()?;
        (!icons.is_empty() || self.u.looks_like_home(f) == Some(true)).then_some(icons)
    }

    /// Letters and a swipe down on the Home Screen open Spotlight. Rows of names are enough for that here: the Home Screen
    /// is known only once its key has led there.
    pub(super) fn before_home_input(&mut self, what: &Do) {
        let opens = match what {
            Do::Type { .. } | Do::Swipe { direction: Direction::Down, .. } => true,
            // by the wheel it did not on a phone for slow turns, 9 of 9, but a fast one of three steps led to a picture that was
            // neither the Home Screen nor Spotlight
            Do::Scroll { .. } | Do::ScrollTo { .. } | Do::ScrollEnd { .. } | Do::Read { .. } | Do::Spotlight => true,
            // and see there
            Do::Drag { hold_ms, .. } => *hold_ms < 400,
            Do::Key { keys, .. } => plan::Key::of(keys).types(),
            _ => false,
        };
        (self.home_icons, self.may_open, self.opens) = (None, false, Opens::Home);
        // whatever sends something may tap: `press_at` decides by what is read here, as nothing may take time there
        if !plan::sends(what) {
            return;
        }
        if self.u.spotlight.load(Relaxed) {
            // a look within the action can still find that nothing had opened, and then this can
            (self.may_open, self.opens) = (opens, Opens::Unsure);
            self.home_icons = self.now().ok().and_then(|f| self.icons_of_home(&f));
            return;
        }
        self.u.screen_before(None);
        let Ok(f) = self.now() else { return };
        if lock(&self.u.app).is_some() {
            // our own actions left an app in front. But it can have ended, or the user pressed Home. Rows of names are not
            // enough here, as an app can have some
            let known = lock(&self.u.home).as_ref().is_some_and(|h| !h.is_empty()) || lock(&self.u.home_look).is_some();
            match self.u.home_shows(&f) {
                Ok(Some(true)) => {}
                // some of its names, but not enough to be sure
                Ok(None) if known && self.u.eyes.state() != VideoState::Black => {}
                _ => return,
            }
        }
        let Some(icons) = self.icons_of_home(&f) else { return };
        self.u.screen_before(Some(f));
        self.may_open = opens;
        self.home_icons = Some(icons);
    }

    /// Asked before each tap, whichever action it belongs to. On the Home Screen one on "Search" opens Spotlight, in any
    /// language: in the middle, between the last row of apps and the dock.
    pub(super) fn on_search(&mut self, s: Spot) -> bool {
        // good for the first one only: after it an app can be open
        let Some(icons) = self.home_icons.take() else { return false };
        let (w, h) = (s.size.0 as f32, s.size.1 as f32);
        let icon = icons.iter().any(|(_, r)| (r.center().0 - s.p.0).abs() < w * 0.12 && (-0.02 * h..0.11 * h).contains(&(r.center().1 - s.p.1)));
        // the places on one phone, with room for others
        !icon && (s.p.0 / w - 0.5).abs() < 0.2 && (0.75..0.95).contains(&(s.p.1 / h))
    }

    /// One input, and whether Spotlight is open after it. Around each one and not around the step: `expect` and `until` look
    /// at the screen before the step is over.
    pub(super) fn run_marked(&mut self, a: &Action) -> Result<()> {
        self.ask_for_step()?;
        let sent = std::mem::take(&mut self.sent);
        self.before_home_input(&a.what);
        self.moves = opens_result(&a.what) == Some(false);
        // the Globe key with a letter opens Notification Center and others
        let globe = matches!(&a.what, Do::Key { keys, .. } if plan::Key::of(keys).globe());
        self.brings = if globe { Brings::Cover } else { Brings::Screen };
        let r = self.run_one(a);
        self.brings = Brings::Screen;
        self.moves = false;
        self.after_home_input(&a.what);
        self.sent |= sent;
        r
    }

    /// Before the screen is looked at for a proof: the Home Screen may show by now, but only a screen at rest proves that.
    pub(super) fn run_for_proof(&mut self, a: &Action) -> Result<()> {
        self.run_marked(a)?;
        if self.sent && self.u.spotlight.load(Relaxed) {
            self.settle_for(self.pace.launch)?;
            // it can come in late, and until then the Home Screen is at rest
            self.whether_it_opened()?;
        }
        Ok(())
    }

    pub(super) fn after_home_input(&mut self, what: &Do) {
        self.may_open = false;
        if self.sent && opens_result(what) == Some(true) {
            self.u.acted_in_spotlight(true);
            // whatever goes wrong here leaves the mark where it is
            let _ = self.look_whether_it_left();
        }
    }

    /// Whether Spotlight shows what `open_app` chose last. Reads no more than its best result.
    pub(super) fn spotlight_is_back(&mut self) -> Result<bool> {
        let Some((name, row)) = lock(&self.u.chosen).clone() else { return Ok(false) };
        match self.top_hit() {
            Err(e) if e.code == Code::ProtectedScreen => Ok(false),
            r => Ok(r?.1.iter().any(|l| {
                // results move up and down as others come in, but keep their column and their size
                let b = l.bounds;
                let there = b.iou(&row) > 0.5 || (b.x - row.x).abs() < row.h * 0.5 && (b.h / row.h - 1.0).abs() < 0.3;
                there && (l.text.contains(&name) || vision::similarity(&l.text, &name) >= 0.88)
            })),
        }
    }

    /// Spotlight's own key, with the mark set by the input itself.
    pub(super) fn spotlight_key(&mut self) -> Result<bool> {
        let was = std::mem::replace(&mut self.may_open, true);
        let to = std::mem::replace(&mut self.opens, Opens::Key);
        let r = self.system_key("spotlight", |h| h.spotlight());
        (self.may_open, self.opens) = (was, to);
        r
    }

    /// Spotlight, opened from a proven Home Screen: nothing there takes text but its field. From an app its key could
    /// just as well close it, and what is typed then lands in that app.
    pub(super) fn open_spotlight(&mut self) -> Result<()> {
        self.not_locked()?;
        for _ in 0..3 {
            self.settle_for(self.pace.launch)?;
            if !self.is_home()? {
                self.go_home()?;
            }
            if !self.is_home()? {
                // it may look like it, but no key was seen to lead there yet: away and back again shows it
                if self.spotlight_key()? {
                    self.settle_for(self.pace.launch)?;
                }
                self.go_home()?;
                if !self.is_home()? {
                    self.detour = true;
                    continue;
                }
            }
            let under = self.now()?;
            self.u.private.store(true, Relaxed);
            if !self.spotlight_key()? {
                let _ = self.nothing_private();
                continue;
            }
            // it comes up in parts, and on a slow phone late. Time only ends the waiting
            let end = Instant::now() + self.pace.spotlight;
            let open = loop {
                // on a slow PC one look can outlast the wait: the last one has to begin after it
                let last = Instant::now() >= end;
                self.settle_for(self.pace.launch)?;
                let now = self.now()?;
                let changed = share(&under, &now);
                // from a proven Home Screen: most of the picture is another one, or part of it and the apps are gone
                let open = (changed >= 0.3 || changed >= 0.1 && !self.is_home()?) && self.field_is_there(&now)?;
                debug::note("spotlight_open", json!({ "open": open, "changed": shape(&under, &now) }));
                if open || last {
                    break open;
                }
                self.pump(Duration::from_millis(50))?;
            };
            if open {
                return Ok(());
            }
        }
        Err(Error::new(Code::TargetNotFound, "Spotlight was not opened for certain, so nothing was typed: its field was not seen, or the Home Screen could not be recognised before, neither by the names of its apps nor by its look"))
    }

    /// The one place that types without being told to. Gives what Spotlight showed before.
    pub(super) fn ask_spotlight(&mut self, text: &str) -> Result<Vec<TextLine>> {
        self.open_spotlight()?;
        let shown = self.top_hit()?.1;
        self.type_out(text, (0, text.chars().count()))?;
        self.cause = Cause::Text;
        self.settle()?;
        Ok(shown)
    }

    pub(super) fn top_hit(&mut self) -> Result<(Frame, Vec<TextLine>)> {
        let f = self.now()?;
        let (w, h) = (size_of(&f).0 as f32, size_of(&f).1 as f32);
        // a picture on its side has less room
        let low = if w > h { 0.5 } else { TOP_HIT.1 };
        let t = Instant::now();
        let r = self.u.reader().read_area(&f, Rect::new(0.0, h * TOP_HIT.0, w, h * (low - TOP_HIT.0)));
        self.clock.vision += self.core.trace.since(Stage::Read, t);
        Ok((f, r.map_err(crate::unit::unreadable)?))
    }

    /// Something to type into: Spotlight's field near the bottom, the keyboard, or a wide field at the top.
    fn field_is_there(&mut self, f: &Frame) -> Result<bool> {
        if vision::wide_field(Thumb::of(&**f)).0 >= 0.9 || vision::keyboard(&f.planes()).is_some() {
            return Ok(true);
        }
        // further down it can be private
        let (f, lines) = self.top_hit()?;
        let w = size_of(&f).0 as f32;
        Ok(lines.iter().any(|l| vision::field_at(&f.planes(), &lines, l.bounds.center()).is_some_and(|b| b.bounds.w >= 0.6 * w)))
    }

    /// Return was pressed or a result tapped: Spotlight has to give way to something else.
    pub(super) fn out_of_spotlight(&mut self, before: &Frame, most: Duration) -> Result<bool> {
        let end = Instant::now() + most;
        loop {
            self.settle()?;
            // results that still come in change much of the picture too, but the one chosen stays in its place
            if self.gave_way(before)? {
                // Spotlight fades out before the app comes in, and its results are gone for a moment when they are renewed
                let t = Instant::now();
                while self.moved.elapsed() < self.pace.launch && t.elapsed() < self.pace.settle_most {
                    self.pump(Duration::from_millis(20))?;
                }
                if self.gave_way(before)? && self.nothing_private() {
                    return Ok(true);
                }
            }
            if Instant::now() > end {
                return Ok(false);
            }
            self.pump(Duration::from_millis(50))?;
        }
    }

    pub(super) fn gave_way(&mut self, before: &Frame) -> Result<bool> {
        let f = match self.now() {
            // an app that hides its screen opened
            Err(e) if e.code == Code::ProtectedScreen => return Ok(true),
            r => r?,
        };
        // that much changes as well when only the results go
        let field = self.u.field_shows(&f)?;
        let (share, back) = (share(before, &f), self.spotlight_is_back()?);
        debug::note("leaving_spotlight", json!({ "share": share, "gone": !back, "field": field }));
        // with nothing to look for, only the size of the change tells
        let least = if lock(&self.u.chosen).is_some() { 0.1 } else { 0.3 };
        // without a field to look for nothing is proven
        Ok(share > least && !back && field == Some(false))
    }

    /// Goes Home when Spotlight is still up after a failure, so that it can't be in the picture that is returned.
    /// False: it may still show.
    pub(super) fn leave_spotlight(&mut self) -> bool {
        if !self.u.private.load(Relaxed) {
            return true;
        }
        if self.check().is_err() || self.u.stall.is_on() {
            return false;
        }
        if self.lost || self.left_open {
            // it was tried just now, or it is meant to stay
            return false;
        }
        // it takes the mark down itself, once something else is proven to show
        self.go_home().is_ok() && !self.u.private.load(Relaxed)
    }
}
