//! `back` and `go`: the plans of [`crate::paging`] on the phone. Every tap goes out once.

use super::run::FIND;
use super::field::{Typing, prompts};
use super::*;
use crate::paging::{Back, Go, Outcome, Page, Step, Why, from_right};

/// The prompt in a search field, as iOS has it in its languages. UNCHECKED: written from memory, only the English one was seen.
/// A wrong or missing word means that the field isn't found, and nothing is typed.
const SEARCH: [&str; 38] = [
    "Search", "Suchen", "Rechercher", "Recherche", "Buscar", "Cerca", "Pesquisar", "Procurar", "Zoek", "Zoeken", "S\u{f6}k", "S\u{f8}g", "S\u{f8}k", "Etsi", "Hae", "Szukaj", "Hledat", "H\u{13e}ada\u{165}", "Keres\u{e9}s",
    "C\u{103}utare", "C\u{103}uta\u{21b}i", "Ara", "\u{41f}\u{43e}\u{438}\u{441}\u{43a}", "\u{41f}\u{43e}\u{448}\u{443}\u{43a}", "\u{391}\u{3bd}\u{3b1}\u{3b6}\u{3ae}\u{3c4}\u{3b7}\u{3c3}\u{3b7}", "\u{691c}\u{7d22}", "\u{ac80}\u{c0c9}",
    "\u{641c}\u{7d22}", "\u{641c}\u{5c0b}", "T\u{ec}m ki\u{1ebf}m", "\u{e04}\u{e49}\u{e19}\u{e2b}\u{e32}", "Cari", "Tra\u{17e}i", "Pretra\u{17e}i", "\u{628}\u{62d}\u{62b}", "\u{5d7}\u{5d9}\u{5e4}\u{5d5}\u{5e9}", "\u{916}\u{94b}\u{91c}\u{947}\u{902}", "\u{916}\u{94b}\u{91c}",
];
/// Pages between the one that shows and the app's first one.
const DEEP: u32 = 8;
/// Turns of the wheel to the top of that page, where the field can hide.
const PULLS: u32 = 8;

/// The line says "Search" and nothing else, but for a glass before it that the reader takes for a letter or two.
fn says_search(line: &str) -> bool {
    let is = |s: &str| SEARCH.iter().any(|w| s.trim().to_lowercase() == w.to_lowercase());
    is(line) || line.trim().split_once(' ').is_some_and(|(a, b)| a.chars().count() <= 2 && is(b))
}

/// A field holds these words and nothing else, but for the same glass.
fn holds(text: &str, words: &str) -> bool {
    let is = |s: &str| vision::similarity(s.trim(), words) >= 0.9;
    is(text) || text.trim().split_once(' ').is_some_and(|(a, b)| a.chars().count() <= 2 && is(b))
}

/// An app's search field.
enum Search {
    /// Empty, with this prompt in it.
    Prompt(String),
    Filled(vision::Field),
}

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
        let end = self.through(most, |p| plan.next(p))?;
        self.tell(end, "label", path)
    }

    /// Like `go`, with the app's own search in place of the way. It taps the arrow back, the search field and one result,
    /// and never presses Return.
    pub(super) fn go_by_search(&mut self, path: &[String], most: Duration) -> Result<()> {
        let Some(label) = path.last().map(|l| l.trim()).filter(|l| !l.is_empty() && path.len() <= 6) else {
            return Err(Error::new(Code::BadRequest, "`path` takes 1 to 6 labels, and the last one is searched for"));
        };
        let field = self.search_field(most)?;
        let what: Do = Do::Type { text: label.into(), verify: false, sensitive: false, newlines: false, submit: false, into: None, replace: true, code_from: None, confirm: false };
        self.before_home_input(&what);
        let target = match field {
            Search::Prompt(text) => Target { text: Some(text), ..Target::default() },
            Search::Filled(field) => {
                self.refill = Some(field);
                Target::default()
            }
        };
        self.prompts = true;
        let typed = self.type_into(&target, &Typing { text: label, replace: true, sensitive: false, submit: false }, most);
        (self.prompts, self.refill) = (false, None);
        self.after_home_input(&what);
        let at = self.no_form();
        typed?;
        let still_open = |e: Error| Error { detail: format!("{}. The app's search is still open", e.detail.trim_end_matches('.')), ..e };
        let Some(at) = at else { return Err(still_open(Error::new(Code::NotConfirmed, "The search field was lost"))) };
        // iOS keeps the words on the way back, and the next search takes their place
        *lock(&self.u.asked) = Some((label.into(), at, size_of(&self.now()?)));
        let mut plan = Go::found(path, at);
        match self.through(most, |p| plan.next(p)).map_err(still_open)? {
            Outcome::Stopped { done: 0, why: Why::Missing(near) } => {
                let above = &path[..path.len() - 1];
                let under = if above.is_empty() { String::new() } else { format!(" under '{}'", above.join(" > ")) };
                Err(still_open(Error::new(Code::TargetNotFound, format!("The search shows no result called exactly '{label}'{under}, so none was opened")).closest(near)))
            }
            end => {
                let title = if let Outcome::Arrived { title: Some(t), .. } = &end { Some(t.clone()) } else { None };
                let sent = matches!(end, Outcome::Unsure { .. });
                self.tell(end, "label", &path[path.len() - 1..]).map_err(|e| if sent { e } else { still_open(e) })?;
                if title.is_some_and(|t| vision::similarity(&t, label) < 0.9) {
                    self.notes.push(format!("The search led to this page: '{label}' may be a row of it, further down too"));
                }
                self.notes.push("The app's search is still open behind this page".into());
                Ok(())
            }
        }
    }

    /// The field on the app's first page, by the words in it. Other pages can have a search of their own, for something else.
    fn search_field(&mut self, most: Duration) -> Result<Search> {
        let none = || Error::new(Code::TargetNotFound, "No search field is seen for certain on this app's first page, so nothing was typed. If its search is open with words in it, clear them. `go` with the whole path does without it");
        for _ in 0..DEEP {
            let mut root = false;
            let mut back = Back::new(Some(1), None);
            match self.through(most, |p| {
                // an arrow there that isn't taken for the way back: nobody knows which page this is
                let start = |x: f32| match from_right(p.lines, p.rtl) {
                    Some(true) => x > 0.67 * p.size.0,
                    _ => x < 0.33 * p.size.0,
                };
                root = !p.arrows.iter().any(|a| a.bounds.center().1 < 0.15 * p.size.1 && start(a.bounds.center().0));
                back.next(p)
            })? {
                Outcome::Arrived { .. } => continue,
                Outcome::Stopped { why: Why::NoArrow, .. } if root => {}
                end => return self.tell(end, "page", &[]).and(Err(none())),
            }
            // it hides while the list isn't at its top, and comes down when that is pulled further
            for _ in 0..PULLS {
                if let Some(w) = self.search_shows()? {
                    return Ok(w);
                }
                self.may_go_on()?;
                let f = self.now()?;
                let (lines, up) = (self.lines(&f)?, 0.7 * size_of(&f).1 as f32 / vision::point_scale(size_of(&f).0, size_of(&f).1));
                let wheel = Do::Scroll { direction: Direction::Up, amount: None, at: None };
                self.before_home_input(&wheel);
                let r = self.turn_wheel(&f, &lines, None, -up);
                self.after_home_input(&wheel);
                r?;
                self.settle()?;
                let g = self.now()?;
                if !differs(&*f, &*g, &self.path) {
                    break;
                }
            }
            return self.search_shows()?.ok_or_else(none);
        }
        Err(Error::new(Code::NotConfirmed, format!("The app's first page did not come after {DEEP} pages back, so nothing was typed")))
    }

    /// The one search field on the screen: by the prompt in it, or by the words that we typed there last.
    fn search_shows(&mut self) -> Result<Option<Search>> {
        let f = self.now()?;
        self.refuse_private(&f)?;
        let lines = self.lines(&f)?;
        let t = Instant::now();
        let planes = f.planes();
        let mut v: Vec<(String, Rect)> = Vec::new();
        for l in lines.iter().filter(|l| says_search(&l.text)) {
            // a row or a button of that name isn't faint, or has no box of its own
            let all = match vision::field_for(&planes, &lines, &l.text) {
                vision::FieldFor::One(x) => vec![x],
                vision::FieldFor::Several(x) => x,
                vision::FieldFor::None(_) => Vec::new(),
            };
            v.extend(all.into_iter().filter(|x| prompts(x) && x.bounds.contains(l.bounds.center())).map(|x| (l.text.clone(), x.bounds)));
        }
        let filled = match &*lock(&self.u.asked) {
            // a result has the same words, but not in this box
            Some((words, at, size)) if v.is_empty() && *size == size_of(&f) => vision::field_at(&planes, &lines, at.center())
                .filter(|x| x.bounds.iou(at) > 0.8 && !x.faint && !x.covered && x.parts == 1 && x.text.as_deref().is_some_and(|t| holds(t, words))),
            _ => None,
        };
        self.clock.vision += t.elapsed();
        Ok(if v.len() == 1 { Some(Search::Prompt(v.remove(0).0)) } else { filled.map(Search::Filled) })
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
                Step::Words => {
                    let said = |v: &[TextLine]| v.iter().map(|l| l.text.clone()).collect::<Vec<_>>();
                    let (was, end, mut looked) = (said(&lines), Instant::now() + most, f.id());
                    while Instant::now() < end {
                        self.pump(end.saturating_duration_since(Instant::now()).min(Duration::from_millis(100)))?;
                        let g = self.now()?;
                        if g.id() != looked && said(&self.lines(&g)?) != was {
                            break;
                        }
                        looked = g.id();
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
