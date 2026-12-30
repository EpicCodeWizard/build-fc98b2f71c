//! Closing an app in the app switcher.
//!
//! The switcher shows what the user did in other apps. It is looked at only to find one card in it: no picture, no text
//! and no other name of it leaves this file, not in an error either.
//!
//! A card is found by the app's own picture: the app is brought to the front, its screen kept in memory, and the smaller
//! copy of it looked for. That it is the app's own screen says the phone's log, and without that nothing is closed. The name above the card, which could not be read on the one phone measured, only serves where
//! the screen can't tell, and to object. That the app is closed says the phone, whose list of processes no longer has it.
//! Nothing else is proof.

use std::sync::atomic::Ordering::SeqCst;

use vision::Copy;

use super::*;

/// Names stand higher than this part of the screen. A guess.
const HEADS: f32 = 0.3;
/// So far from the middle a card may stand to be flicked, as a part of the width.
const MIDDLE: f64 = 0.12;
/// A card's width as a part of the screen's. Measured on one phone, and only used to tell a card's place by its name.
const CARD: f32 = 0.68;
/// Sideways looks for the card, and moves to bring it to the middle. By its picture it is among the first.
const LOOKS: u32 = 20;
const NEAR: u32 = 4;
const MOVES: u32 = 5;
/// The flick: from the middle of the screen, and off it. On one phone 3 of 4 closed the app, and one sprang back.
const FLICK: (f64, f64) = (0.5, 0.05);
const FLICK_TIME: Duration = Duration::from_millis(180);
const FLICKS: u32 = 2;
/// Two pictures of one card are this much alike, and the next best place is so much less. 0.95 was measured.
const ALIKE: f32 = 0.85;
const AHEAD: f32 = 0.1;
/// Two places as good as this are two cards of one look. Lists of two apps came to 0.83.
const TWIN: f32 = 0.9;
/// Less than this is another card.
const OTHER: f32 = 0.7;

/// An app's own screen at 1/8 size, in memory only.
struct Shot {
    px: Vec<u8>,
    width: usize,
    height: usize,
    /// Where AssistiveTouch's button may lie over it, as parts of the screen.
    holes: Vec<Rect>,
}

/// Places along the edges that look like that button. One too many only leaves out a little of the picture.
fn buttons(f: &Frame) -> Vec<Rect> {
    let (p, (w, h)) = (f.planes(), size_of(f));
    let pt = vision::point_scale(w, h);
    let (w, h) = (w as f32, h as f32);
    let mut v: Vec<Rect> = Vec::new();
    for size in [50.0 * pt, 58.0 * pt] {
        for x in [2.0, 8.0].iter().flat_map(|m| [m * pt, w - size - m * pt]) {
            for y in (0..((h - size) / (4.0 * pt)) as usize).map(|i| i as f32 * 4.0 * pt) {
                let r = Rect::new(x, y, size, size);
                if v.len() < 6 && !v.iter().any(|q| q.contains(r.center())) && system::like_button(&p, &r) {
                    v.push(r.grow(8.0 * pt));
                }
            }
        }
    }
    v
}

impl Shot {
    fn of(f: &Frame, known: Option<Rect>) -> Shot {
        let (t, (w, h)) = (Thumb::of(&**f), size_of(f));
        let holes = known.map_or_else(|| buttons(f), |r| vec![r.grow(4.0 * vision::point_scale(w, h))]);
        let holes = holes.into_iter().map(|r| Rect::new(r.x / w as f32, r.y / h as f32, r.w / w as f32, r.h / h as f32)).collect();
        Shot { px: t.px.to_vec(), width: t.width, height: t.height, holes }
    }

    fn thumb(&self) -> Thumb<'_> {
        Thumb::from((&self.px[..], self.width, self.height))
    }
}

/// What tells a card.
enum Sign {
    Name,
    Picture(Shot),
}

/// Where the card stands: its middle as a part of the width.
enum Card {
    Here(f64),
    Missing,
    /// Two of it. Further on only one of them may show, and that proves nothing.
    Twins,
    /// Something like it.
    Unclear,
}

/// One app that is to be closed.
struct Hunt<'a> {
    app: &'a App,
    /// Its processes right before the flick.
    old: Vec<u32>,
    mark: Sign,
    /// The names of all apps on this phone.
    installed: Vec<String>,
    /// The size of its card, once seen: it stays the same.
    seen: Option<Copy>,
}

impl Exec<'_> {
    pub(super) fn close_app(&mut self, asked: &str) -> Result<()> {
        // before a word about whether it runs
        self.core.app_refused(self.ask.client.id, self.u, asked)?;
        let app = self.installed(asked)?;
        self.watch_front();
        let old = match app.id.as_ref().map(|id| self.running(id)) {
            Some(Ok(Running::No)) => {
                self.notes.push(format!("'{}' isn't running, so there was nothing to close. The app switcher may still show an old card of it", app.name));
                return Ok(());
            }
            Some(Ok(Running::Yes(v))) => v,
            _ => Vec::new(),
        };
        let end = self.close(&app, &old)?;
        self.notes.push(format!("'{}' was closed{}", app.name, if end == Fate::Again { ". iOS has started it again in the background" } else { "" }));
        Ok(())
    }

    /// Quits a running app. Ends on the Home Screen, and in an error where the phone doesn't say that its process is gone.
    pub(super) fn close(&mut self, app: &App, old: &[u32]) -> Result<Fate> {
        let name = &*app.name;
        self.not_locked()?;
        if self.u.mouse() == Mouse::Suspect {
            return Err(Error::new(Code::PhoneNotReady, "The iPhone ignores the wheel and shortens drags just now, so no card can be flicked away. `setup` with `repair` may help"));
        }
        // the card is found by the picture of what opens under this name, and only the log says that it is this app
        let Some(id) = &app.id else {
            return Err(Error::new(Code::NotPermitted, format!("Several parts of iOS are called '{name}', and nothing tells which of them would be closed. Nothing was sent")));
        };
        if !self.u.front.reads(self.u.me.get().and_then(|w| w.upgrade()), self.ask.cancelled) {
            return Err(Error::new(Code::NotPermitted, format!("Only the iPhone's log can prove that the app to be closed is '{name}', and it isn't being read: that needs the cable. Nothing was sent")));
        }
        let began = Instant::now();
        let mark = self.take_shot(app)?;
        took(began, "it is in front and its picture is taken");
        if matches!(self.u.front.now(), phone::FrontApp::App(now) if now != *id) {
            return Err(self.not_that_app(name)?);
        }
        let f = self.now().ok().or_else(|| self.last.clone());
        if f.is_some_and(|f| size_of(&f).0 > size_of(&f).1) {
            return Err(Error::new(Code::NotPermitted, format!("'{name}' is shown on its side, and its card in the app switcher stands otherwise then. Nothing was closed: ask the user to hold the iPhone upright")));
        }
        let installed = self.u.apps().unwrap_or_default().into_iter().map(|a| a.name).collect();
        let mut h = Hunt { app, old: old.to_vec(), mark, installed, seen: None };
        self.open_switcher()?;
        took(began, "the switcher is open");
        let r = self.search(&mut h).and_then(|at| match at {
            Some(x) => self.flick_card(&mut h, x),
            None => Err(unclear(name)),
        });
        // iOS may drop the mice on the way back from there, seen 2 of 3 times
        self.u.note_mouse(Mouse::Unknown);
        let end = r?;
        took(began, "its process is gone");
        self.leave_switcher().map_err(|e| Error::new(Code::NotConfirmed, format!("'{name}' was closed, but the way back to the Home Screen can't be confirmed: {}", e.detail)))?;
        took(began, "the Home Screen is proven");
        Ok(end)
    }

    /// Leaves what opened under this name, as its card would be taken for the app's.
    fn not_that_app(&mut self, name: &str) -> Result<Error> {
        self.app(None);
        self.go_home()?;
        let why = format!("Something opened under the name '{name}', and the iPhone's log didn't name it as that app. So nothing was closed, and the phone was sent back to its Home Screen");
        Ok(Error { retryable: false, ..Error::new(Code::TargetNotFound, why) })
    }

    /// Brings the app to the front and keeps its picture, unless that can't tell it from others.
    fn take_shot(&mut self, app: &App) -> Result<Sign> {
        self.show_app(app)?;
        if self.unsure.take().is_some() {
            return Err(self.not_that_app(&app.name)?);
        }
        // the pointer still lies where the app was opened
        self.input(false, |h| h.park())?;
        self.settle_for(self.pace.launch * 3)?;
        let f = match self.now() {
            Err(e) if e.code == Code::ProtectedScreen => return Ok(Sign::Name),
            r => r?,
        };
        let known = self.find_button(&f)?.map(|b| b.0);
        let shot = Shot::of(&f, known);
        // one colour looks like any other
        let tells = vision::tells(shot.thumb());
        debug::note("card_shot", json!({ "tells": tells, "holes": shot.holes.len() }));
        Ok(if tells { Sign::Picture(shot) } else { Sign::Name })
    }

    /// From here on nothing is shown until the Home Screen is proven to be back.
    pub(super) fn open_switcher(&mut self) -> Result<()> {
        if self.u.eyes.recording().is_some() {
            return Err(Error::new(Code::NotPermitted, "A recording is running, and the app switcher would show the user's other apps in it. Stop the recording first"));
        }
        self.u.private.store(true, Relaxed);
        self.u.switcher.store(true, SeqCst);
        match self.system_key("app_switcher", |h| h.app_switcher()) {
            Err(e) if matches!(e.code, Code::NotPermitted | Code::BadRequest) => self.assistive_menu(SystemMenu::AppSwitcher),
            Ok(false) => Err(Error::new(Code::TargetNotFound, "The app switcher did not open")),
            r => r.map(drop),
        }
    }

    /// Lines that can be the names above the cards: nothing but the status bar stands over them.
    fn heads(&mut self, f: &Frame) -> Result<Vec<(String, Rect)>> {
        let h = size_of(f).1 as f32;
        let all: Vec<(String, Rect)> = self.all_lines(f)?.iter().map(|l| (l.text.trim().to_owned(), l.bounds)).collect();
        let over = |r: &Rect| all.iter().any(|(_, q)| q.y > h * 0.05 && q.bottom() < r.y && q.x < r.x + r.w && q.x + q.w > r.x);
        Ok(all.iter().filter(|(_, r)| r.center().1 < h * HEADS && r.y > h * 0.03 && !over(r)).cloned().collect())
    }

    fn find_card(&mut self, h: &mut Hunt) -> Result<(Card, Frame)> {
        self.settle_for(self.pace.launch)?;
        let f = self.now()?;
        let card = match &h.mark {
            Sign::Name => {
                let heads = self.heads(&f)?;
                let mut same: Vec<_> = heads.iter().filter(|a| a.0 == h.app.name).collect();
                // the page on the card can have that title too, further down. Two cards have theirs side by side
                let top = same.iter().map(|a| a.1.y).fold(f32::MAX, f32::min);
                same.retain(|a| a.1.y < top + a.1.h);
                match same[..] {
                    // the name stands near the left edge of its card, after the icon
                    [one] => Card::Here((one.1.x - 38.0 * vision::point_scale(size_of(&f).0, size_of(&f).1)) as f64 / size_of(&f).0 as f64 + CARD as f64 / 2.0),
                    [] if self.reads_names(h, &heads) => Card::Missing,
                    [_, _, ..] => Card::Twins,
                    _ => Card::Unclear,
                }
            }
            Sign::Picture(shot) => {
                let t = Instant::now();
                let found = vision::find_copy(shot.thumb(), Thumb::of(&*f), h.seen, &shot.holes);
                self.clock.vision += t.elapsed();
                if let Some((best, second)) = found {
                    debug::note("card", json!({ "score": best.score, "second": second, "x": best.x, "y": best.y, "scale": best.scale }));
                }
                match found {
                    Some((best, second)) if best.score >= ALIKE && second <= best.score - AHEAD => {
                        h.seen = Some(best);
                        Card::Here(best.x as f64)
                    }
                    Some((best, second)) if best.score >= ALIKE && second >= TWIN => Card::Twins,
                    Some((best, _)) if best.score < OTHER => Card::Missing,
                    _ => Card::Unclear,
                }
            }
        };
        Ok((card, f))
    }

    /// Some name above the cards is that of an app on this phone, letter by letter, and none is nearly the one looked for.
    fn reads_names(&self, h: &Hunt, heads: &[(String, Rect)]) -> bool {
        let known = |n: &String| h.installed.contains(n);
        heads.iter().any(|a| known(&a.0)) && !heads.iter().any(|a| !known(&a.0) && vision::similarity(&a.0, &h.app.name) >= 0.7)
    }

    /// Whose name stands above the card at `x`: that of the app looked for, letter by letter, or of another app of this phone. That
    /// is so where it was opened under a name that something else has too, or two apps look the same. None: no name was read there.
    fn own_name(&mut self, h: &Hunt, x: f64, f: &Frame) -> Result<Option<bool>> {
        let w = size_of(f).0 as f32;
        let (left, right) = ((x as f32 - CARD / 2.0) * w, (x as f32 + CARD / 2.0) * w);
        // an older card's name can reach in from the left
        let heads = self.heads(f)?;
        let names: Vec<&String> = heads.iter().filter(|(_, r)| r.x > left && r.x < right - w * 0.2).map(|(n, _)| n).collect();
        let other = names.iter().any(|n| **n != h.app.name && h.installed.contains(*n));
        let own = names.iter().any(|n| **n == h.app.name);
        Ok(if other { Some(false) } else { own.then_some(true) })
    }

    /// Pushes the cards sideways and holds still at the end, so that they stay where they are put.
    fn push_cards(&mut self, part: f64) -> Result<()> {
        let part = part.clamp(-0.6, 0.6);
        let (a, b) = ((0.5 - part / 2.0, 0.55), (0.5 + part / 2.0, 0.55));
        // too short a way would be a tap, and that opens a card
        let size = size_of(&self.now()?);
        self.reach(&[a, b], size)?;
        let way = no_tap(a, b, size, self.u.mouse() == Mouse::Taken)?;
        self.input(true, move |h| h.drag(&way, Duration::ZERO, Duration::from_millis(400), Duration::from_millis(300)))?;
        self.cause = Cause::Other;
        // it would lie over the card
        self.input(false, |h| h.park())
    }

    /// Looks through the cards and brings the right one to the middle: where it stands then. Older ones are further left,
    /// newer ones can stand further right. None: none of them is it for certain.
    fn search(&mut self, h: &mut Hunt) -> Result<Option<f64>> {
        let most = if matches!(h.mark, Sign::Name) { LOOKS } else { NEAR };
        let (mut looks, mut moves, mut turned) = (0, 0, false);
        // by name first the older ones. By its picture it is the newest, on the right, and may stand half off the screen
        let mut way = if matches!(h.mark, Sign::Name) { 0.4 } else { -0.4 };
        loop {
            let (mut card, f) = self.find_card(h)?;
            if looks == 0 && moves == 0 && matches!((&card, &h.mark), (Card::Here(x), Sign::Picture(_)) if *x < 0.4) {
                // another app's page of the same kind: the app itself was used last, and stands further right
                (card, h.seen) = (Card::Unclear, None);
            }
            let Card::Here(x) = card else {
                // names that can't be read here can't be read further on
                if looks >= most || matches!((&card, &h.mark), (Card::Twins, _) | (Card::Unclear, Sign::Name)) {
                    return Ok(None);
                }
                looks += 1;
                self.push_cards(way)?;
                self.settle_for(self.pace.launch)?;
                let now = self.now()?;
                if share(&f, &now) < 0.3 {
                    // the last card
                    if turned {
                        return Ok(None);
                    }
                    (way, turned) = (-way, true);
                }
                continue;
            };
            if (x - 0.5).abs() <= MIDDLE {
                let other = self.own_name(h, x, &f)? == Some(false);
                debug::note("card_found", json!({ "x": x, "another_name": other }));
                return Ok((!other).then_some(x));
            }
            if moves >= MOVES {
                return Ok(None);
            }
            moves += 1;
            self.push_cards(0.5 - x)?;
        }
    }

    fn ended(&self, h: &Hunt) -> Fate {
        h.app.id.as_ref().map_or(Fate::Unknown, |id| Fate::of(&h.old, &self.running(id)))
    }

    /// One flick, and one more only where the card is seen to be back.
    fn flick_card(&mut self, h: &mut Hunt, mut x: f64) -> Result<Fate> {
        let name = h.app.name.clone();
        let mut away = false;
        for n in 1..=FLICKS {
            // before the card is looked for, as connecting again takes seconds
            let size = size_of(&self.now()?);
            self.reach(&[(x, FLICK.0), (x, FLICK.1)], size)?;
            // iOS can have ended it since and started it again, and then its new number isn't this flick's work
            match h.app.id.as_ref().map(|id| self.running(id)) {
                Some(Ok(Running::No)) => return Ok(Fate::Gone),
                Some(Ok(Running::Yes(v))) => h.old = v,
                _ => h.old.clear(),
            }
            // it has to be where it was at this moment
            let began = Instant::now();
            let (Card::Here(now), before) = self.find_card(h)? else { return Err(unclear(&name)) };
            took(began, "for the last look at its card alone");
            if (now - x).abs() > 0.05 {
                return Err(Error::new(Code::StaleFrame, format!("The card of '{name}' moved, so it was not flicked")));
            }
            self.input(true, move |a| a.drag(&[(now, FLICK.0), (now, FLICK.1)], Duration::ZERO, FLICK_TIME, Duration::ZERO))?;
            took(began, "it was flicked");
            self.cause = Cause::Other;
            // the process says it before the cards are at rest again, and nothing but that is the proof
            let soon = Instant::now() + self.pace.launch * 6;
            while Instant::now() < soon {
                match self.ended(h) {
                    e @ Fate::Gone => return Ok(e),
                    // a new number alone is no proof: its card has to be gone, too
                    Fate::Again => break,
                    Fate::Still => {
                        self.pump(Duration::from_millis(50))?;
                    }
                    Fate::Unknown => break,
                }
            }
            let end = Instant::now() + self.pace.system * 2;
            let mut back = false;
            while !back && Instant::now() < end {
                let e = self.ended(h);
                if e == Fate::Gone || e == Fate::Again && away {
                    return Ok(e);
                }
                let (card, f) = self.find_card(h)?;
                (away, back) = match card {
                    // the other cards have moved up, or the switcher closed itself after its last one
                    Card::Missing => (share(&before, &f) >= 0.1, false),
                    // at rest again and still running
                    Card::Here(_) => (false, true),
                    Card::Twins | Card::Unclear => (away, false),
                };
                debug::note("flicked", json!({ "try": n, "away": away, "back": back, "process": format!("{e:?}") }));
                if away && e == Fate::Unknown {
                    break;
                }
                self.pump(Duration::from_millis(50))?;
            }
            if !back {
                break;
            }
            if n == FLICKS {
                return Err(Error::new(Code::TargetNotFound, format!("The card of '{name}' sprang back {n} times: it is still open")));
            }
            let Some(at) = self.search(h)? else { break };
            x = at;
        }
        let why = match (self.ended(h), away) {
            (e @ Fate::Gone, _) | (e @ Fate::Again, true) => return Ok(e),
            (Fate::Again, false) => "its process is a new one, but its card may still be there",
            (Fate::Still, true) => "its card is gone, but its process is still there. Another app with the same look may have been closed in its place",
            (Fate::Still, false) => "its process is still there",
            (_, true) => "its card is gone, but the phone doesn't say whether its process is too",
            _ => "neither its card nor its process tells",
        };
        Err(Error::new(Code::NotConfirmed, format!("Whether '{name}' was closed can't be confirmed: {why}")))
    }

    /// By the usual key: a tap beside the cards could hit one that is hardly to be seen, and open it. Ends on the proven
    /// Home Screen.
    fn leave_switcher(&mut self) -> Result<()> {
        self.settle_for(self.pace.launch)?;
        if !self.is_home()? {
            self.go_home()?;
        }
        if !self.is_home()? {
            return Err(Error::new(Code::TargetNotFound, "the Home Screen could not be recognised"));
        }
        self.app(None);
        self.u.switcher.store(false, SeqCst);
        if self.nothing_private() { Ok(()) } else { Err(Error::new(Code::TargetNotFound, "Spotlight may still be open")) }
    }
}

/// For tests: how long the parts of it take.
fn took(began: Instant, what: &str) {
    if cfg!(debug_assertions) {
        eprintln!("CLOSE {} ms, {what}", began.elapsed().as_millis());
    }
}

fn unclear(name: &str) -> Error {
    Error::new(Code::TargetNotFound, format!("Which card of the app switcher belongs to '{name}' is not clear, so none was flicked"))
}
