//! `back` and `go`: the plans of [`crate::paging`] on the phone. Every tap goes out once.

use super::run::FIND;
use super::*;
use crate::paging::{Back, Go, Outcome, Page, Step, Why};

impl Exec<'_> {
    pub(super) fn back(&mut self, times: u32, a: &Action) -> Result<()> {
        let until = a.until.as_ref().and_then(|c| c.text.clone());
        let times = (until.is_none() || times > 1).then_some(times.clamp(1, 5));
        let mut plan = Back::new(times, until.as_deref());
        let most = a.timeout_ms.map_or(FIND, Duration::from_millis);
        let end = self.through(most, |p| plan.next(p))?;
        self.tell(end, "page", &[])
    }

    pub(super) fn go(&mut self, path: &[String], most: Duration) -> Result<()> {
        if path.is_empty() || path.len() > 6 {
            return Err(Error::new(Code::BadRequest, "`path` takes 1 to 6 labels"));
        }
        let mut plan = Go::new(path);
        let r = self.through(most, |p| plan.next(p));
        if self.refused.is_some() {
            // the pages before are open: with a yes it goes on at this label
            self.rest = vec![Do::Go { path: path[(plan.done as usize).min(path.len() - 1)..].to_vec() }.into()];
        }
        self.tell(r?, "label", path)
    }

    fn through(&mut self, most: Duration, mut next: impl FnMut(&Page) -> Step) -> Result<Outcome> {
        // the screen before the last tap
        let mut old: Option<Frame> = None;
        let mut sent = false;
        loop {
            self.may_go_on()?;
            self.settle()?;
            let f = self.now()?;
            // titles and labels of it would come back in a note or an error
            self.refuse_private(&f)?;
            self.not_locked()?;
            let size = size_of(&f);
            let (w, h, pt) = (size.0 as f32, size.1 as f32, vision::point_scale(size.0, size.1));
            let lines = self.lines(&f)?;
            let t = Instant::now();
            let planes = f.planes();
            let switches: Vec<Rect> = vision::elements(&planes, &lines).into_iter().filter(|e| e.kind == vision::ElementKind::Switch).map(|e| e.bounds).collect();
            let red: Vec<Rect> = lines.iter().map(|l| l.bounds).filter(|b| vision::is_red(&planes, *b)).collect();
            let arrows = vision::arrows(&planes, Rect::new(0.0, 0.0, w, (0.25 * h).max(120.0 * pt)));
            // None: the screen turned, which the plan sees by its size
            let changed = old.as_ref().map_or(Some(Vec::new()), |o| changes(Thumb::of(&**o), &*f, &self.path)).unwrap_or_else(|| vec![Rect::new(0.0, 0.0, w, h)]);
            self.clock.vision += t.elapsed();
            let rtl = self.u.known_facts().and_then(|f| f.language).is_some_and(|l| ["ar", "he", "fa", "ur"].iter().any(|r| l.to_ascii_lowercase().starts_with(r)));
            // the app can end at any time, and then a label could be the name of another app, or "Search"
            if self.u.home_shows(&f)? == Some(true) {
                if !sent {
                    return Err(Error::new(Code::NotPermitted, "The Home Screen or Spotlight shows, and this goes through the pages of an app. `open_app` opens one"));
                }
                self.app_still_shows()?;
                return Err(Error::new(Code::NotConfirmed, "The app ended or was left: the Home Screen shows. Nothing was sent after that"));
            }
            let step = next(&Page { lines: &lines, size: (w, h), pt, arrows: &arrows, switches: &switches, red: &red, changed: &changed, rtl });
            match step {
                Step::Tap(r) => {
                    self.app_still_shows()?;
                    let s = Spot::of(r, &f);
                    self.basis = Some(Basis::Seen(f.clone()));
                    self.arrive_at(s)?;
                    // the pointer took its time to get there
                    self.app_still_shows()?;
                    old = Some(self.now()?);
                    sent = true;
                    // the Home Screen isn't always known, and Spotlight can open from it. That has to be marked before the next look
                    let tap = Do::Tap { target: Target::default(), count: None };
                    self.before_home_input(&tap);
                    let r = self.press_at(s, false, |h, p| h.tap(p, 1));
                    self.after_home_input(&tap);
                    r?;
                }
                Step::Wait => {
                    let end = Instant::now() + most;
                    while Instant::now() < end && !differs(&*f, &*self.now()?, &self.path) {
                        self.pump(end.saturating_duration_since(Instant::now()).min(Duration::from_millis(100)))?;
                    }
                }
                Step::Find(label) => {
                    self.app_still_shows()?;
                    let t = Target { text: Some(label), ..Target::default() };
                    sent = true;
                    let search = Do::ScrollTo { target: t.clone(), direction: None, max_scrolls: None };
                    self.before_home_input(&search);
                    let found = self.scroll_to(&t, None, 15);
                    self.after_home_input(&search);
                    match found {
                        // the plan looks for itself, and says what it saw
                        Err(e) if !matches!(e.code, Code::TargetNotFound | Code::AmbiguousTarget) => return Err(e),
                        _ => {}
                    }
                }
                Step::Done(o) => return Ok(o),
            }
        }
    }

    fn tell(&mut self, end: Outcome, what: &str, path: &[String]) -> Result<()> {
        let titled = |t: &Option<String>| t.as_ref().map_or("a page without a title".into(), |t| format!("'{}'", t.chars().take(40).collect::<String>()));
        let (done, why, sure) = match end {
            Outcome::Opened { .. } => {
                self.notes.push("The last tap opened a box, not a page. Nothing in it was pressed".into());
                return Ok(());
            }
            Outcome::Arrived { pages: 0, title } => {
                self.notes.push(format!("Nothing was sent: this is {} already", titled(&title)));
                return Ok(());
            }
            Outcome::Arrived { title, .. } => {
                self.notes.push(format!("Now on {}", titled(&title)));
                return Ok(());
            }
            Outcome::Stopped { done, why } => (done, why, true),
            Outcome::Unsure { done, why } => (done, why, false),
        };
        let next = path.get(done as usize).map(|l| format!("'{l}'")).unwrap_or_else(|| "the back arrow".into());
        let (code, said, near) = match why {
            Why::NoArrow => (Code::TargetNotFound, "No single back arrow is seen at the top. A cross or Cancel is never pressed by this: it can throw input away".into(), Vec::new()),
            Why::Missing(v) if path.is_empty() => (Code::TargetNotFound, "No page with that title came".into(), v),
            Why::Missing(v) => (Code::TargetNotFound, format!("{next} is not on this page"), v),
            Why::Several(v) => (Code::AmbiguousTarget, format!("Several rows are called {next}: `tap` one with `nth` or `near`"), v),
            Why::IsTitle => (Code::TargetNotFound, format!("{next} is this page's title, and no row of it"), Vec::new()),
            Why::MaybeHere => (Code::NotConfirmed, "That text is on this page, though not as its title".into(), Vec::new()),
            Why::Switch => (Code::BadRequest, format!("{next} is a switch and opens no page"), Vec::new()),
            Why::Red => (Code::NotPermitted, format!("{next} is written in red: it may delete or sign out, so `go` doesn't tap it"), Vec::new()),
            Why::Consent => (Code::NotPermitted, format!("{next} is in a box and allows, buys or installs something: `go` doesn't press it. If the user wants that, `answer` it with `confirm: true`"), Vec::new()),
            Why::NoAnswer => (Code::NotConfirmed, format!("The tap on {next} changed nothing"), Vec::new()),
            Why::NoPage => (Code::NotConfirmed, format!("The tap on {next} did something, but no new page was proven to open"), Vec::new()),
            Why::Question(_) => (Code::NotConfirmed, "A box came up instead. Nothing in it was pressed".into(), Vec::new()),
        };
        let so_far = if done > 0 { format!("{done} {what}{} went well. ", if done == 1 { "" } else { "s" }) } else { String::new() };
        let mut e = Error::new(code, format!("{so_far}{said}")).closest(near);
        e.retryable &= sure;
        Err(e)
    }
}
