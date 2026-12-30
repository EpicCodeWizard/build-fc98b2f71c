//! `read` and `scroll` with `to`: the plans of [`crate::reading`] on the phone. Only the wheel is used.

use super::system::like_button;
use super::*;
use crate::join::Text;
use crate::long::Long;
use crate::reading::{self, Act, Far, Limits, Read, View};

/// So long before the batch's time is over a long read ends by itself, with what it has.
const SPARE: Duration = Duration::from_secs(10);
/// Turns of the wheel to an end that doesn't come.
const TURNS: u32 = 30;
/// The wheel moved a page so shortly before that iOS still takes it.
const LATELY_TURNED: Duration = Duration::from_secs(20);
/// What is known of the wheel once a page moves neither way.
#[derive(Clone, Copy, PartialEq)]
enum Wheel {
    /// It moved a page a moment ago.
    Works,
    /// A new connection, and the one before took it.
    Renewed,
    /// Nobody has seen it work, but the page ends well above the bottom.
    Unsure,
    Dead,
}

impl Wheel {
    /// What can be said of a page that fits the screen. None: that nothing proves it.
    fn says(self) -> Option<&'static str> {
        match self {
            Wheel::Works | Wheel::Renewed => Some("the page scrolls neither way, and the wheel worked before, so this should be all of it"),
            Wheel::Unsure => Some("nothing moved, and the page seems to end here, well above the bottom. Not proven: the wheel has moved nothing on this connection yet"),
            Wheel::Dead => None,
        }
    }
}

/// Something that moved this lately at a page's end may be loading.
const LATELY: Duration = Duration::from_millis(150);

/// A long picture in the making.
struct Film<'a> {
    long: Long,
    to: &'a str,
    /// What [`crate::unit::Unit::privates`] said before the first picture.
    seen: u64,
    facts: Vec<(String, String)>,
}

impl Exec<'_> {
    pub(super) fn read(&mut self, text: Option<&str>, direction: Option<Direction>, region: Option<Region>, save_to: Option<&str>, a: &Action) -> Result<()> {
        if matches!(direction, Some(Direction::Left | Direction::Right)) {
            return Err(Error::new(Code::BadRequest, "`read` goes `down` or `up`"));
        }
        self.settle()?;
        let f = self.now()?;
        self.refuse_private(&f)?;
        self.in_an_app(&f)?;
        match text {
            Some(t) => self.read_row(t, region, a),
            None => self.read_page(direction == Some(Direction::Up), region, save_to, a),
        }
    }

    /// Spotlight has the user's contacts, messages and searches, and the app switcher the other apps. Nothing in them is
    /// read, not even for an error.
    pub(super) fn refuse_private(&mut self, f: &Frame) -> Result<()> {
        // the mark of Spotlight can be old: a picture that shows something else takes it down
        let hidden = self.u.private.load(Relaxed) || self.u.switcher.load(SeqCst) || self.u.spotlight.load(Relaxed) && !matches!(self.spotlight_part(f)?, Part::All);
        if hidden {
            return Err(Error::new(Code::NotPermitted, "Spotlight or the app switcher may be open, and nothing in them is read out. `open_app` opens an app, and `home` leaves"));
        }
        Ok(())
    }

    /// An app can end by itself, and iOS then goes back to Spotlight if the app was opened there.
    fn in_an_app(&mut self, f: &Frame) -> Result<()> {
        if self.u.home_shows(f)? == Some(true) {
            return Err(Error::new(Code::NotPermitted, "The Home Screen or Spotlight shows, and it is not read out. `open_app` opens an app"));
        }
        Ok(())
    }

    fn read_row(&mut self, label: &str, region: Option<Region>, a: &Action) -> Result<()> {
        let t = Target { text: Some(label.into()), region, ..Target::default() };
        let s = self.locate(&t, a.timeout_ms.map_or(Duration::from_millis(3000), Duration::from_millis), false)?;
        let f = self.now()?;
        // this one can end up in the answer as a picture
        self.refuse_private(&f)?;
        let lines = self.lines(&f)?;
        let Some(own) = lines.iter().find(|l| l.bounds.contains(s.p)) else {
            return Err(Error::new(Code::TargetNotFound, format!("'{label}' moved while it was read")));
        };
        // the label and its value can be one line to the reader
        let mut row: Vec<TextLine> = reading::row(&lines, &own.bounds).into_iter().cloned().collect();
        let t = Instant::now();
        let switch = vision::elements(&f.planes(), &lines).into_iter().find(|e| e.kind == vision::ElementKind::Switch && (e.bounds.center().1 - s.p.1).abs() < e.bounds.h * 0.6);
        self.clock.vision += t.elapsed();
        let alone = row.is_empty() && own.words.len() <= label.split_whitespace().count();
        row.push(own.clone());
        let mut said = vision::plain_text(&row);
        if let Some(e) = &switch {
            said.push_str(match e.label.rsplit(", ").next() {
                Some("on") => "  [switch: on]",
                Some("off") => "  [switch: off]",
                _ => "  [switch: can't be told]",
            });
        } else if alone {
            self.notes.push(format!("Nothing was read beside '{label}'. That doesn't mean it has no value: a single 0 is never read. The picture shows the row"));
            let w = size_of(&f).0 as f32;
            let area = Rect::new(0.0, own.bounds.y - own.bounds.h, w, 3.0 * own.bounds.h);
            let f = self.u.presentable(f)?;
            let (s, _) = self.encode(|u| u.shots.zoom(&f, area))?;
            self.images.push(crate::screen::image_of(&s));
        }
        self.reads.push(said);
        Ok(())
    }

    fn read_page(&mut self, up: bool, region: Option<Region>, save_to: Option<&str>, a: &Action) -> Result<()> {
        let seen = self.u.privates();
        // our pointer goes out of the picture first
        let first = if save_to.is_some() { self.bare_view()? } else { self.now()? };
        let size = size_of(&first);
        let (area, pt) = (region.map(|r| self.map(&first).native_rect(r)), vision::point_scale(size.0, size.1));
        let at = area.map(|r| Spot { p: r.center(), size });
        let limits = Limits { screens: a.max.unwrap_or(10).clamp(1, 40), until: a.until.as_ref().and_then(|c| c.text.clone()), letters: if save_to.is_some() { usize::MAX } else { Limits::default().letters } };
        let mut plan = Read::new(up, (size.0 as f32, size.1 as f32), pt, limits);
        let mut film = save_to.map(|to| Film { long: Long::new(up, pt), to, seen, facts: Vec::new() });
        let mut button = None;
        let mut before: Option<Frame> = None;
        let mut turns = 0;
        // where our own pointer stands
        let mut turned = None;
        let (taken, mut wheel) = (self.u.mouse() == Mouse::Taken, Wheel::Dead);
        loop {
            if let Err(e) = self.may_go_on() {
                // what was read goes out in any case
                let _ = self.give(plan, wheel, film, Some("told to stop"));
                return Err(e);
            }
            let f = self.now()?;
            self.refuse_private(&f)?;
            if self.in_an_app(&f).is_err() {
                // ends a recording; the text that was read goes out in any case
                let _ = self.app_still_shows();
                return self.give(plan, wheel, film, Some("the app ended or was left"));
            }
            if size_of(&f) != size {
                return self.give(plan, wheel, film, Some("the screen turned while it was read"));
            }
            let all = self.lines(&f)?;
            let lines: Vec<TextLine> = all.iter().filter(|l| area.is_none_or(|r| r.contains(l.bounds.center()))).cloned().collect();
            let t = Instant::now();
            let same = before.as_ref().is_some_and(|b| at_rest(&**b, &*f, &self.path));
            let drawn = before.as_ref().filter(|_| !same && lines.len() < 6).and_then(|b| drawn(&b.planes(), &f.planes(), (0.15 * size.1 as f32, 0.85 * size.1 as f32)));
            self.clock.vision += t.elapsed();
            if button.is_none() {
                // text under its rim can spoil its shape on one screen
                button = self.button_over(&f)?;
            }
            let disc = 24.0 * pt;
            let pointer = turned.map(|p: (f32, f32)| Rect::new(p.0 - disc / 2.0, p.1 - disc / 2.0, disc, disc));
            let hidden: Vec<Rect> = button.into_iter().chain(pointer).collect();
            let act = plan.next(View { lines: &lines, same, drawn, busy: self.restless.elapsed() < LATELY, hidden: &hidden });
            before = Some(f.clone());
            if let Some(m) = &mut film {
                if let Some(b) = button {
                    m.long.button(b);
                }
                let (off, part, zone) = plan.place();
                if m.long.wants(off, part) {
                    let g = self.all_of_it(f.clone())?;
                    let t = Instant::now();
                    let mut p = self.u.photo(&g)?;
                    m.facts = std::mem::take(&mut p.facts);
                    let text: Vec<Rect> = all.iter().map(|l| l.bounds).collect();
                    m.long.add(p, off, part, zone, &hidden, &text);
                    self.clock.encode += t.elapsed();
                }
                if m.long.torn {
                    // another part of the page, or no part of it: the user can have opened something just now
                    return self.give(plan, wheel, film, Some("the next screen could not be joined for certain, and is left out of the picture"));
                }
            }
            if Instant::now() + SPARE > self.end && !matches!(act, Act::Done(_)) {
                plan.stop();
                return self.give(plan, wheel, film, None);
            }
            match act {
                Act::Roll(points) => {
                    turns += 1;
                    (self.ask.progress)(turns as f64, 0.0, "read".into());
                    turned = Some(self.turn_wheel(&f, &all, at, points)?);
                }
                Act::Rest(d) => self.wait(d)?,
                Act::CheckWheel => {
                    wheel = self.wheel_arrives(taken, &f)?;
                    // turning it again would tell nothing new
                    if matches!(wheel, Wheel::Works | Wheel::Unsure) {
                        plan.fits();
                        return self.give(plan, wheel, film, None);
                    }
                }
                Act::Done(reading::End::Fits) if wheel == Wheel::Dead => return self.give(plan, wheel, film, Some(scroll::STUCK)),
                Act::Done(_) => return self.give(plan, wheel, film, None),
            }
        }
    }

    /// AssistiveTouch's button, which hides what is under it: as it is known, or by its size, its look and its place at a side.
    fn button_over(&mut self, f: &Frame) -> Result<Option<Rect>> {
        if let Some((r, _)) = self.find_button(f)? {
            return Ok(Some(r));
        }
        let (lines, planes) = (self.lines(f)?, f.planes());
        let (w, pt) = (planes.width as f32, vision::point_scale(planes.width, planes.height));
        let t = Instant::now();
        let r = vision::elements(&planes, &lines).into_iter().map(|e| e.bounds).find(|r| {
            let side = r.x < 20.0 * pt || r.right() > w - 20.0 * pt;
            side && (40.0 * pt..80.0 * pt).contains(&r.w) && (r.w - r.h).abs() < 0.15 * r.w && like_button(&planes, r)
        });
        self.clock.vision += t.elapsed();
        Ok(r)
    }

    /// One turn, and the rest after it.
    fn turn_wheel(&mut self, f: &Frame, lines: &[TextLine], at: Option<Spot>, points: f32) -> Result<(f32, f32)> {
        self.app_still_shows()?;
        let s = self.wheel_spot(f, lines, at);
        let p = s.point();
        self.path.go(s.p);
        self.input(true, move |h| h.roll(p, 0.0, points as f64))?;
        self.cause = Cause::Other;
        // iOS counts turns closer than this as one that gets faster
        self.settle_for(self.pace.launch)?;
        let (after, part) = self.whether_it_opened()?;
        if matches!(part, Part::Nothing) {
            return Err(Error::new(Code::ProtectedScreen, HIDDEN));
        }
        let went = self.went(f, &after, true, true)?.map(f64::abs);
        if went.is_some_and(|w| w >= 1.0) {
            self.u.note_mouse(Mouse::Taken);
        }
        // short of what was asked: it can stand past its edge now, where neither its place nor a turn back counts
        if went.is_some_and(|w| w < points.abs() as f64 * 0.5) {
            self.rest_at_edge()?;
        }
        Ok(s.p)
    }

    /// Neither way moved anything: a page that fits the screen, or iOS dropped our mice, which looks the same.
    fn wheel_arrives(&mut self, taken: bool, f: &Frame) -> Result<Wheel> {
        if self.u.wheel_worked(LATELY_TURNED) {
            return Ok(Wheel::Works);
        }
        // a longer page goes on down to the bar
        let (h, lines) = (size_of(f).1 as f32, self.lines(f)?);
        if !lines.is_empty() && !lines.iter().any(|l| (0.6 * h..0.88 * h).contains(&l.bounds.center().1)) {
            return Ok(Wheel::Unsure);
        }
        if !self.renew_mouse()? {
            return Ok(Wheel::Dead);
        }
        // it can take a while until iOS listens to the new ones
        self.wait(self.pace.adopt)?;
        // it did on the connection before, too
        Ok(if taken { Wheel::Renewed } else { Wheel::Dead })
    }

    /// The text goes out in any case. What is torn ends the batch, so that nothing is built on it.
    fn give(&mut self, plan: Read, wheel: Wheel, film: Option<Film>, broken: Option<&str>) -> Result<()> {
        let (t, end) = plan.finish();
        let Text { mut text, gaps, doubts, changed, alike, covered } = t;
        let last = match end {
            _ if broken.is_some() => "stopped",
            Some(reading::End::End) => "end of the page",
            Some(reading::End::Fits) => wheel.says().unwrap_or("stopped"),
            Some(reading::End::Loading) => "end, but something there still moves: more may be loading",
            Some(reading::End::Found) => "stopped at the text asked for",
            Some(reading::End::Limit) => "more follows: `read` again goes on from here",
            Some(reading::End::Torn) | None => "stopped: too little follows on",
        };
        // the picture has it all, and the text would cost what it was to save
        let film = match film {
            Some(m) => {
                let t = Instant::now();
                let (mut v, _, over) = m.long.finish();
                v.iter_mut().for_each(|p| p.facts = m.facts.clone());
                // a long page takes its time: the phone, its user and the app in front are asked again
                let may = || {
                    self.u.hand_is_off(self.ask.cancelled)?;
                    self.u.is_open_now()?;
                    // off and on again in between counts, too. That the call's time is over doesn't
                    if self.u.awake.left() != self.left_then {
                        return Err(self.u.why_shut(crate::awake::refused(crate::awake::Phone::Unknown)));
                    }
                    self.core.barred(self.ask.client.id, self.u)
                };
                let said = self.core.save_long(self.u, &v, m.to, m.seen, &may);
                self.clock.encode += t.elapsed();
                self.notes.extend(said?);
                self.notes.push(format!("From the top of the page down: {last}"));
                Some(over)
            }
            None => {
                text.push_str(&format!("\n[{last}]"));
                self.reads.push(text);
                None
            }
        };
        let mut say = |yes: bool, s: &str| if yes { self.notes.push(s.into()) };
        if let Some(over) = film {
            say(over, "AssistiveTouch's button or the pointer hides a small part of the page in the picture");
        }
        say(film.is_none() && gaps > 0, "The text has gaps: rows may be missing or repeated there");
        say(film.is_none() && doubts > 0, "Lines that end in [?] read differently the second time, or were seen only once. Check them in a picture before you rely on them");
        say(changed, "The list changed while it was read: rows may be missing or repeated");
        say(covered, "Something lay over the page for a moment, such as a banner. Its text is left out, and a row under it may be missing");
        say(alike, "Many rows look alike: among them rows may be missing or repeated");
        if let Some(why) = broken {
            let what = if end == Some(reading::End::Fits) { "Only this screen was read, and nothing proves that it is all" } else { "Not all was read" };
            return Err(Error::new(Code::NotConfirmed, format!("{what}: {why}")));
        }
        if end == Some(reading::End::Torn) {
            return Err(Error::new(Code::NotConfirmed, "Not all was read: again and again nothing on the screen followed on from what was read before"));
        }
        Ok(())
    }

    pub(super) fn scroll_end(&mut self, to: End, at: Option<&Target>, most: Duration) -> Result<()> {
        let at = match at {
            Some(t) => Some(self.locate(t, most, false)?),
            None => None,
        };
        self.settle()?;
        let up = to == End::Top;
        let first = self.now()?;
        let size = size_of(&first);
        let mut plan = Far::new(up, size.1 as f32 / vision::point_scale(size.0, size.1), TURNS);
        let mut before: Option<Frame> = None;
        let (taken, mut wheel) = (self.u.mouse() == Mouse::Taken, Wheel::Dead);
        loop {
            self.may_go_on()?;
            let f = self.now()?;
            // after a long way hardly a line is in both pictures, and that it moved is all that counts
            let went = match &before {
                Some(b) => self.went(b, &f, true, true)?.map(|w| w as f32),
                None => None,
            };
            let act = plan.next(went, self.restless.elapsed() < LATELY);
            before = Some(f.clone());
            if Instant::now() + SPARE > self.end && !matches!(act, Act::Done(_)) {
                return Err(Error::new(Code::NotConfirmed, "Not at the end yet, and the time is over: send it again to go on"));
            }
            match act {
                Act::Roll(points) => {
                    let lines = self.lines(&f)?;
                    self.turn_wheel(&f, &lines, at, points)?;
                }
                Act::Rest(d) => self.wait(d)?,
                Act::CheckWheel => {
                    wheel = self.wheel_arrives(taken, &f)?;
                    if let Some(s) = wheel.says().filter(|_| wheel != Wheel::Renewed) {
                        self.notes.push(s.into());
                        return Ok(());
                    }
                }
                Act::Done(reading::End::End) => return Ok(()),
                Act::Done(reading::End::Fits) => match wheel.says() {
                    Some(s) => {
                        self.notes.push(s.into());
                        return Ok(());
                    }
                    None => return Err(Error::new(Code::NotConfirmed, format!("Nothing moved: {}", scroll::STUCK))),
                },
                Act::Done(reading::End::Loading) => {
                    self.notes.push("At the end, but something there still moves: more may be loading".into());
                    return Ok(());
                }
                Act::Done(_) => return Err(Error::new(Code::NotConfirmed, format!("Still not at the end after {TURNS} turns: the list may have none. Send it again to go on"))),
            }
        }
    }
}
