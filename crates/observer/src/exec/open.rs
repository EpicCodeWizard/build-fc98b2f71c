//! Opening an app or a web address.

use super::*;

/// The same but for spaces, signs and capitals: nobody says "Input Probe" with its space for sure.
fn same_name(a: &str, b: &str) -> bool {
    let plain = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let (p, q) = (plain(a), plain(b));
    // a name of signs only has nothing else to go by
    if p.is_empty() || q.is_empty() { a.trim() == b.trim() } else { p == q }
}

/// An app by the name that its icon has.
pub(super) struct App {
    pub(super) name: String,
    /// None: several parts of iOS have this name.
    pub(super) id: Option<String>,
}

fn find_app(all: &[AppInfo], asked: &str) -> Option<App> {
    let app = |a: &AppInfo| App { name: a.name.clone(), id: Some(a.bundle_id.clone()) };
    if let Some(a) = all.iter().find(|a| a.bundle_id.eq_ignore_ascii_case(asked)) {
        return Some(app(a));
    }
    let mut same: Vec<_> = all.iter().filter(|a| a.name == asked).collect();
    if same.is_empty() {
        same = all.iter().filter(|a| same_name(&a.name, asked)).collect();
    }
    let first = same.first()?;
    // iOS has hidden parts of its own that share names. Which of them opens can't be told
    Some(if same.len() == 1 { app(first) } else { App { name: first.name.clone(), id: None } })
}

/// How far down, in points, an app's row may reach. On a phone the name of the app ended at 192 in all 290 looks, and a
/// suggestion with the same word, which opens something else, stood at 287.
pub(crate) const APP_ROW: f32 = 230.0;

/// Up to three installed apps with names like this one.
fn like(name: &str, apps: Vec<AppInfo>) -> Vec<String> {
    let mut near: Vec<_> = apps.into_iter().map(|a| (vision::similarity(&a.name, name), a.name)).filter(|a| a.0 > 0.6).collect();
    near.sort_by(|a, b| b.0.total_cmp(&a.0));
    near.into_iter().take(3).map(|a| a.1).collect()
}

const PASSED: &str = "it came to the front, but another app is there now";

impl Exec<'_> {
    /// Which app is in front, as far as our own actions tell.
    pub(super) fn app(&self, name: Option<&str>) {
        // what was typed before stands in another app
        self.u.typed.store(false, Relaxed);
        self.u.wrote.store(false, Relaxed);
        // and is asked again how it is turned
        self.u.lies.store(0, Relaxed);
        *lock(&self.u.turn_of) = None;
        *lock(&self.u.app) = name.map(str::to_owned);
    }

    /// Spotlight or the Home Screen gave way to something after that name was chosen there. That can be a page, a contact or
    /// an offer with the same name: only the phone's log can say that it is the app, and without it nobody claims so.
    pub(super) fn opened(&mut self, app: &App, since: &Mark) -> Result<()> {
        self.app(Some(&app.name));
        let said = app.id.as_ref().map_or(Said::Nothing, |id| self.u.front.since(since, id, self.ask.cancelled));
        debug::note("front", json!({ "said": match said { Said::ThatApp => "that app", Said::Another(_) => "another", Said::Passed => "another by now", Said::Nothing => "nothing" } }));
        let why = match said {
            // not which one: it can be a blocked app, and what is on the phone is told as little as possible
            Said::Another(_) => {
                self.go_home()?;
                "another app came up, not the one asked for. The phone was sent back to its Home Screen".to_owned()
            }
            Said::Passed => PASSED.to_owned(),
            Said::ThatApp | Said::Nothing => {
                self.settle_for(self.pace.launch)?;
                // the picture is there long before the line about it
                let home = said == Said::ThatApp && self.u.front.now() == phone::FrontApp::Nobody || self.home_stays()?;
                if false && said == Said::ThatApp && matches!(self.u.front.now(), phone::FrontApp::App(id) if Some(&id) != app.id.as_ref()) {
                    PASSED.to_owned()
                } else if home {
                    "the Home Screen shows: it didn't start, or was gone again right after its start".to_owned()
                } else {
                    if said == Said::Nothing {
                        self.unsure = Some((app.name.clone(), "app"));
                    }
                    return Ok(());
                }
            }
        };
        self.app(None);
        Err(Error { retryable: false, ..Error::new(Code::TargetNotFound, format!("'{}' is not open: {why}", app.name)) })
    }

    /// A slow app leaves the Home Screen for a while before it comes.
    fn home_stays(&mut self) -> Result<bool> {
        let end = Instant::now() + self.pace.spotlight;
        loop {
            // on a slow PC one look can outlast the wait: the last one has to begin after it
            let last = Instant::now() >= end;
            if !self.is_home()? {
                return Ok(false);
            }
            if last {
                return Ok(true);
            }
            self.pump(Duration::from_millis(50))?;
        }
    }

    /// What is told about that at the end of the batch.
    pub(super) fn not_sure(&mut self, last: bool, (name, what): &(String, &str)) {
        // every agent reads this after every app it opens
        let mut note = format!("Opened by the name '{name}'; not proven to be that {what}.");
        if !self.u.front.is_open() {
            note += " The iPhone's log, which could tell, isn't being read: that needs the cable.";
        }
        if last {
            let seen = self.settle().and_then(|()| self.now()).and_then(|f| Ok((self.lines(&f)?, f)));
            note += &match seen {
                Ok((lines, f)) => heading(&lines, &f).map(|t| t.chars().take(40).collect::<String>()).map_or(" No title yet: it may still be loading".into(), |t| format!(" On top: '{t}'")),
                Err(_) => " Its screen can't be shown".into(),
            };
        }
        self.notes.push(note);
    }

    /// The result with this name. Looks until one is there, and gives up early when the typing changed nothing.
    pub(super) fn app_hit(&mut self, name: &str, shown: &[TextLine]) -> Result<Option<(Frame, Vec<TextLine>, Rect)>> {
        let q = TextQuery { matching: TextMatch::Exact, ..TextQuery::from(name) };
        let (start, end) = (Instant::now(), Instant::now() + self.pace.spotlight);
        let (mut looked, mut last_look) = (0, false);
        loop {
            let (f, lines) = self.top_hit()?;
            if f.id() != looked || last_look {
                looked = f.id();
                // the reader's slips; short names are too easily like others
                let close = |l: &&TextLine| name.chars().count() >= 5 && vision::similarity(&l.text, name) >= 0.88;
                let exact = vision::find_all(&lines, &q).into_iter().map(|m| m.bounds);
                // the topmost of both kinds: were the app's name read with a slip, a suggestion of the same word further down
                // would be taken for it. And none as far down as those stand
                let pt = vision::point_scale(size_of(&f).0, size_of(&f).1);
                let hit = exact.chain(lines.iter().filter(close).map(|l| l.bounds)).min_by(|a, b| a.y.total_cmp(&b.y)).filter(|r| r.bottom() <= APP_ROW * pt);
                debug::note("top_hit", json!({ "lines": lines.len(), "hit": hit.is_some(), "y": hit.map(|r| r.y / size_of(&f).1 as f32) }));
                if let Some(r) = hit {
                    if self.holds(&f, r, None)? {
                        return Ok(Some((f, lines, r)));
                    }
                    continue;
                }
            }
            if last_look {
                return Ok(None);
            }
            let nothing = start.elapsed() >= self.pace.system && alike(shown, &lines);
            if nothing || Instant::now() >= end {
                last_look = true;
                continue;
            }
            self.pump(Duration::from_millis(50))?;
        }
    }

    /// By name or bundle ID, as the phone's list has it. None: not in it, or it can't be read. Of two apps with one name
    /// neither is meant.
    pub(super) fn which_app(&self, asked: &str) -> Result<Option<App>> {
        let asked = asked.trim();
        let mut all = self.u.apps().unwrap_or_default();
        if find_app(&all, asked).is_none() {
            // it may have been installed since the list was read
            self.u.forget_apps();
            all = self.u.apps().unwrap_or_default();
        }
        let Some(app) = find_app(&all, asked) else { return Ok(None) };
        let twins: Vec<_> = all.into_iter().filter(|a| same_name(&a.name, &app.name)).collect();
        if twins.len() > 1 && twins.iter().any(|a| !a.system) {
            return Err(Error::new(Code::TargetNotFound, format!("Several apps on this iPhone are called '{}', and nothing on its screen tells them apart. Ask the user which one, then tap its icon", app.name)).closest(twins.into_iter().map(|a| a.bundle_id).collect()));
        }
        Ok(Some(app))
    }

    /// For what is only done to an app that is surely there.
    pub(super) fn installed(&self, asked: &str) -> Result<App> {
        self.which_app(asked)?.ok_or_else(|| {
            let apps = self.u.apps().unwrap_or_default();
            let why = if apps.is_empty() { "This iPhone's list of installed apps could not be read".into() } else { format!("No app called '{}' is in this iPhone's list of installed apps", asked.trim()) };
            Error::new(Code::TargetNotFound, format!("{why}, so nothing was sent. `apps` with `list` has the names")).closest(like(asked.trim(), apps))
        })
    }

    pub(super) fn open_app(&mut self, asked: &str, fresh: bool) -> Result<()> {
        self.core.app_refused(self.ask.client.id, self.u, asked)?;
        self.watch_front();
        if fresh {
            let app = self.installed(asked)?;
            return self.restart(&app);
        }
        match self.which_app(asked)? {
            Some(app) => self.show_app(&app),
            None => {
                self.pressed_row = false;
                self.only_search(asked.trim(), self.u.apps().unwrap_or_default())
            }
        }
    }

    /// Lines of the log only tell what comes after they are asked for.
    pub(super) fn watch_front(&self) {
        self.u.front.start(self.u.me.get().and_then(|w| w.upgrade()));
    }

    /// Quits it if it runs, and opens it. Another process proves that. Many apps then show the page they had before.
    fn restart(&mut self, app: &App) -> Result<()> {
        let not = |why: &str| Error::new(Code::NotPermitted, format!("`fresh` needs proof that '{}' started anew, and there is none: {why}. Nothing was sent. `close_app` and then `open_app` do it without that proof", app.name));
        let id = app.id.clone().ok_or_else(|| not("several parts of iOS have this name"))?;
        let old = match self.running(&id) {
            Ok(Running::No) => Vec::new(),
            Ok(Running::Yes(v)) => v,
            Ok(Running::Unsure(why)) => return Err(not(why)),
            Err(e) => return Err(not(e.detail.trim_end_matches('.'))),
        };
        if old.is_empty() {
            return self.show_app(app);
        }
        self.close(app, &old)?;
        self.show_app(app)?;
        let end = Instant::now() + self.pace.system * 2;
        while Fate::of(&old, &self.running(&id)) != Fate::Again {
            if Instant::now() >= end {
                return Err(Error::new(Code::NotConfirmed, format!("'{}' was closed and opened, but the phone shows no new process of it", app.name)));
            }
            self.pump(Duration::from_millis(50))?;
        }
        self.notes.push(format!("'{}' was started anew. It may still show the page it had before", app.name));
        Ok(())
    }

    pub(super) fn running(&self, id: &str) -> Result<Running> {
        self.u.usb()?.running(id)
    }

    pub(super) fn show_app(&mut self, app: &App) -> Result<()> {
        let name = app.name.clone();
        self.pressed_row = false;
        self.not_locked()?;
        self.settle_for(self.pace.launch)?;
        // Home can lead back to Spotlight with its last search. Keys may do nothing there, a tap does
        let mut found = lock(&self.u.chosen).as_ref().is_some_and(|c| c.0 == name) && self.spotlight_is_back()?;
        if found {
            self.u.private.store(true, Relaxed);
            if self.open_result(app, &[])? {
                return Ok(());
            }
        }
        let (mut odd, mut why) = (false, None);
        for _ in 0..2 {
            if self.pressed_row {
                break;
            }
            let shown = match self.ask_spotlight(&name) {
                // the icon may still be there. But not against somebody who uses the phone
                Err(e) if !self.lost && matches!(e.code, Code::TargetNotFound | Code::UntypableText) => {
                    why = Some(e);
                    break;
                }
                r => r?,
            };
            if self.app_hit(&name, &shown)?.is_some() {
                found = true;
                if self.open_result(app, &shown)? {
                    return Ok(());
                }
            } else if !alike(&shown, &self.top_hit()?.1) {
                // it took the keys and found something else. Typing the same again won't help
                odd = true;
                break;
            }
        }
        if self.open_icon(app)? {
            return Ok(());
        }
        if let Some(e) = why {
            return Err(e);
        }
        if found {
            return Err(Error::new(Code::TargetNotFound, format!("'{name}' was tapped in Spotlight, and the app may not have opened: Spotlight, or something that looks like it, still showed. No picture is given of it. It was closed again; `home` and a tap on the app's icon is another way")));
        }
        // near misses come from the phone's app list, never from what Spotlight showed
        let apps = self.u.apps().unwrap_or_default();
        let installed = apps.iter().any(|a| same_name(&a.name, &name));
        let why = match (odd, installed) {
            (true, true) => format!("Spotlight did not find '{name}', which is installed. It may be a hidden app, or switched off for Spotlight, or the phone's keyboard is set to another language, so that other letters arrive"),
            _ => format!("Spotlight's best result is not an app called '{name}'"),
        };
        Err(Error::new(Code::TargetNotFound, why).closest(like(&name, apps)))
    }

    /// Opens the result with this name that Spotlight shows.
    pub(super) fn open_result(&mut self, app: &App, shown: &[TextLine]) -> Result<bool> {
        let name = &*app.name;
        for _ in 0..4 {
            let Some((f, _, r)) = self.app_hit(name, shown)? else { return Ok(false) };
            *lock(&self.u.chosen) = Some((name.to_owned(), r));
            // one that was there before the typing doesn't prove that the keys arrive
            if !shown.iter().any(|l| l.text == name && l.bounds.iou(&r) > 0.5) {
                self.keep_way("spotlight");
            }
            // the row itself, never Return: that takes whatever is first by then, a contact or a button of a question.
            // Results still move about, so it is only pressed where it still is
            let s = Spot::of(r, &f);
            self.basis = Some(Basis::Seen(f.clone()));
            // it asks the phone, which takes time: not between the last look at the row and the press
            let since = self.u.front.mark();
            match self.arrive_at(s) {
                Ok(()) => {
                    self.press_app(s)?;
                    self.cause = Cause::Other;
                    self.u.field_at(&f, name, r)?;
                    if self.out_of_spotlight(&f, self.pace.spotlight)? {
                        self.u.note_ground(&f);
                        self.opened(app, &since)?;
                        return Ok(true);
                    }
                    // the picture proves nothing, but the phone may say it
                    if let Some(id) = &app.id
                        && self.u.front.since(&since, id, self.ask.cancelled) == Said::ThatApp
                        && self.u.spotlight_gone(true)
                    {
                        self.u.note_ground(&f);
                        self.opened(app, &since)?;
                        return Ok(true);
                    }
                    // no second tap in Spotlight: what else stands there with this name is not the app
                    self.pressed_row = true;
                    return Ok(false);
                }
                // an earlier search was still showing, and gives way to this one: read again
                Err(e) if e.code == Code::StaleFrame => {}
                Err(e) => return Err(e),
            }
        }
        Ok(false)
    }

    /// The app's icon on the Home Screen, if this page has it. Pages are not turned: that would be a drag over icons.
    pub(super) fn open_icon(&mut self, app: &App) -> Result<bool> {
        if !self.is_home()? {
            self.go_home()?;
        }
        let f = self.now()?;
        let Some((_, r)) = self.app_grid(&f)?.into_iter().find(|g| g.0 == app.name) else { return Ok(false) };
        let s = Spot::of(r, &f);
        self.basis = Some(Basis::Seen(f.clone()));
        let since = self.u.front.mark();
        self.arrive_at(s)?;
        self.press_app(s)?;
        self.cause = Cause::Other;
        let end = Instant::now() + self.pace.spotlight;
        while Instant::now() < end {
            self.settle_for(self.pace.launch)?;
            let gone = match self.now() {
                Err(e) if e.code == Code::ProtectedScreen => true,
                r => share(&f, &r?) > 0.1 && !self.is_home()?,
            };
            if gone {
                self.opened(app, &since)?;
                // nobody tapped a row of Spotlight here: it looks like it by itself
                if self.u.spotlight.load(Relaxed) && !(app.id.is_some() && self.u.front.known() == app.id && self.u.spotlight_gone(true)) {
                    self.app(None);
                    return Err(Error { retryable: false, ..Error::new(Code::ProtectedScreen, format!("The icon of '{}' was tapped, and what shows now looks like Spotlight, which can come up by itself when an app goes away. So no picture of it is given. `home` leads out", app.name)) });
                }
                return Ok(true);
            }
            self.pump(Duration::from_millis(50))?;
        }
        Ok(false)
    }

    /// Types it into Spotlight and presses the line that is this address, never Return: that takes whatever comes first,
    /// which may be a contact.
    pub(super) fn open_url(&mut self, url: &str, confirm: bool) -> Result<()> {
        let want = address::check(url, confirm)?;
        if let Some(app) = crate::blocked::app_of_link(url) {
            self.core.app_refused(self.ask.client.id, self.u, app)?;
        }
        if let address::Address::Link(_) = want {
            self.ask_about(proto::approve::Act::Allow, format!("Open the link {}, which can start something in an app", url.trim()))?;
        }
        for _ in 0..2 {
            let shown = self.ask_spotlight(url.trim())?;
            let end = Instant::now() + self.pace.spotlight;
            let mut tried: Vec<Rect> = Vec::new();
            loop {
                let (f, lines) = self.top_hit()?;
                // it can be there twice, in a field above the results too, where a tap does nothing
                let under = |r: Rect| tried.last().is_none_or(|t| r.y >= t.bottom());
                let row = lines.iter().find(|l| address::names(&want, &l.text) && !shown.iter().any(|s| s.text == l.text) && under(l.bounds));
                let Some((text, r)) = row.map(|l| (l.text.clone(), l.bounds)) else {
                    if Instant::now() >= end {
                        break;
                    }
                    self.pump(Duration::from_millis(50))?;
                    continue;
                };
                if !self.holds(&f, r, None)? {
                    continue;
                }
                *lock(&self.u.chosen) = Some((text, r));
                // with the address above it too, this row is a result: the field stands on top
                let result = lines.iter().any(|l| address::names(&want, &l.text) && l.bounds.bottom() <= r.y);
                let s = Spot::of(r, &f);
                self.basis = Some(Basis::Seen(f.clone()));
                match self.arrive_at(s) {
                    Ok(()) => {
                        self.press_at(s, false, |h, p| h.tap(p, 1))?;
                        self.cause = Cause::Other;
                        self.u.field_at(&f, url.trim(), r)?;
                        if self.out_of_spotlight(&f, self.pace.spotlight)? {
                            self.u.note_ground(&f);
                            if self.home_stays()? {
                                return Err(Error::new(Code::NotConfirmed, "The address was tapped, and the Home Screen shows: nothing has opened. It is not tapped again, as it may still come. Look at the screen first"));
                            }
                            self.unsure = Some((url.trim().chars().take(60).collect(), "page"));
                            return Ok(());
                        }
                        tried.push(r);
                        // only the topmost can have been the field, where a tap does nothing. Any other may be a link that is
                        // slow to open, and the next row would open it a second time
                        if result || tried.len() >= 2 {
                            break;
                        }
                    }
                    Err(e) if e.code == Code::StaleFrame => {}
                    Err(e) => return Err(e),
                }
            }
            // the link may only be slow to come: typed and tapped again, it would run twice
            if !tried.is_empty() {
                return Err(Error::new(Code::NotConfirmed, "The address was tapped and Spotlight did not give way. It may still open, so it is not tapped again. Look at the screen before trying it once more"));
            }
        }
        Err(Error::new(Code::TargetNotFound, "Spotlight showed no result that is this address, so nothing was opened"))
    }

    /// A name that the list of installed apps doesn't have: nobody knows whether that list is in the phone's language, so the
    /// app may well be there. But Spotlight's row of that name can also be an offer of the App Store, a contact or a page.
    /// So it is searched for and left to whoever looks at the picture.
    pub(super) fn only_search(&mut self, name: &str, apps: Vec<AppInfo>) -> Result<()> {
        self.not_locked()?;
        self.settle_for(self.pace.launch)?;
        let shown = self.ask_spotlight(name)?;
        // until the results are there, whether or not the name is among them
        self.app_hit(name, &shown)?;
        self.settle()?;
        let why = if apps.is_empty() { "this iPhone's list of installed apps could not be read" } else { "this name is not in this iPhone's list of installed apps, which may have its names in another language" };
        let near = match like(name, apps) {
            v if v.is_empty() => String::new(),
            v => format!(". Near names in the list: {}", v.join(", ")),
        };
        // a picture goes with it, as it is what decides now. Only down to where the row of an app can stand: below that
        // Spotlight has contacts, messages and mails with this word
        let f = self.now()?;
        let (w, pt) = (size_of(&f).0 as f32, vision::point_scale(size_of(&f).0, size_of(&f).1));
        self.typed_in_spotlight(name)?;
        let (wide, high) = self.show_part(&f, Rect::new(0.0, 0.0, w, (APP_ROW + 20.0) * pt))?;
        self.left_open = true;
        Err(Error::new(Code::AmbiguousTarget, format!("Not sure about '{name}': {why}. Spotlight is open and was searched for it, and nothing was tapped. Look at the image (frame_id {}, {}x{}, the upper part of the screen): if the top row is the app, tap it by its position in that image. It can also be an offer of the App Store, a contact or a page{near}", f.id(), wide, high)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_is_known_by_its_id_or_its_only_name() {
        let app = |name: &str, id: &str| AppInfo { bundle_id: id.into(), name: name.into(), version: "1".into(), system: true, file_sharing: false, executable: String::new() };
        let all = [app("Calendar", "com.apple.mobilecal"), app("Notes", "com.apple.mobilenotes"), app("Notes", "com.apple.notes.part"), app("booking", "a.b"), app("Booking", "c.d")];
        let found = |s: &str| find_app(&all, s).map(|a| (a.name, a.id));
        let is = |n: &str, id: Option<&str>| Some((n.to_owned(), id.map(str::to_owned)));
        assert_eq!(found("com.Apple.MobileCal"), is("Calendar", Some("com.apple.mobilecal")));
        assert_eq!(found("calendar"), is("Calendar", Some("com.apple.mobilecal")));
        assert_eq!(found("Notes"), is("Notes", None));
        assert_eq!(found("Booking"), is("Booking", Some("c.d")));
        assert_eq!(found("Cal"), None);
    }
}
