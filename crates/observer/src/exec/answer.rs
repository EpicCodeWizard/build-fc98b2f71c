//! Pressing the button of a question that the agent names, once. Whether iOS or an app asks can't be told by looking, so
//! nothing here claims to know.

use std::sync::OnceLock;

use super::field::not_confirmed;
use super::*;
use vision::Popup;

/// A question may take this long to go.
const GOES: Duration = Duration::from_millis(2500);
/// Of what it says, in an answer to the agent.
const LONG: usize = 200;

/// The buttons with which iOS 26.1 gives a permission, buys, subscribes or installs, in all its languages, and with a
/// minus those that refuse one. Folded as by `fold`. From Apple's own strings, as published in
/// github.com/kishikawakatsumi/applelocalization-tools.
const WORDS: &str = include_str!("consent.txt");

fn fold(s: &str) -> String {
    let s: String = s.chars().filter(|c| !matches!(c, '\u{200b}'..='\u{200f}')).map(|c| if c == '\u{2019}' { '\'' } else { c }).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ").trim_end_matches(['\u{2026}', '.', ' ']).to_lowercase()
}

/// The button allows, buys or installs something, as far as its words tell. An app can use others: this is a net, no proof.
pub(super) fn consents(label: &str) -> bool {
    type Words = (HashSet<&'static str>, HashSet<&'static str>);
    static ALL: OnceLock<Words> = OnceLock::new();
    let (yes, no) = ALL.get_or_init(|| {
        let (no, yes): (Vec<_>, Vec<_>) = WORDS.lines().partition(|l| l.starts_with('-'));
        (yes.into_iter().collect(), no.into_iter().map(|l| &l[1..]).collect())
    });
    let l = fold(label);
    if no.contains(&*l) {
        return false;
    }
    // "Buy for $4.99", "Allow Access"
    let begins = |w: &&str| l.strip_prefix(*w).is_some_and(|rest| rest.is_empty() || rest.starts_with(|c: char| !c.is_alphanumeric()) || !w.is_ascii() && w.chars().all(|c| c as u32 >= 0x2e80));
    yes.contains(&*l) || yes.iter().any(begins)
}

pub(super) fn shown(s: &str) -> String {
    if s.chars().count() > LONG { s.chars().take(LONG).chain(['\u{2026}']).collect() } else { s.to_owned() }
}

fn names(p: &Popup) -> String {
    p.buttons.iter().map(|b| b.label.as_str()).collect::<Vec<_>>().join(", ")
}

/// A question in one line, for the agent.
pub(super) fn told(p: &Popup) -> String {
    format!("In front: \"{}\" [{}]", shown(&p.text), names(p))
}

fn same(a: &Popup, b: &Popup) -> bool {
    a.text == b.text && names(a) == names(b)
}

impl Exec<'_> {
    /// Pictures from before the question: only by comparing can one that darkens nothing be told from a card of the page.
    fn earlier(&self) -> Vec<Frame> {
        let sent = self.sight.last().and_then(|s| self.u.eyes.recent(s.frame));
        [self.prior.clone(), self.typed_on.clone(), sent].into_iter().flatten().collect()
    }

    fn popup_in(&mut self, f: &Frame, before: &[Frame]) -> Result<Option<Popup>> {
        let lines = self.lines(f)?;
        let t = Instant::now();
        let p = vision::popup(&f.planes(), &lines, None).or_else(|| before.iter().filter(|b| b.id() != f.id() && size_of(b) == size_of(f)).find_map(|b| vision::popup(&f.planes(), &lines, Some(&b.planes()))));
        self.clock.vision += t.elapsed();
        Ok(p)
    }

    /// The question in front once it stands still, and the picture it was read in.
    fn standing(&mut self, before: &[Frame], end: Instant) -> Result<Option<(Popup, Frame)>> {
        let mut last: Option<(Popup, u64)> = None;
        let (mut looked, mut last_look) = (0, false);
        loop {
            let f = self.now()?;
            if looked != f.id() {
                looked = f.id();
                last = self.popup_in(&f, before)?.map(|p| (p, f.id()));
            }
            // reading took a while: only what stands there now counts
            if let Some((p, id)) = &last
                && self.moved.elapsed() >= self.pace.still
                && self.now()?.id() == *id
            {
                return Ok(Some((p.clone(), f)));
            }
            if last_look && self.now()?.id() == looked {
                return Ok(None);
            }
            // reading takes time, and the picture of this moment decides
            last_look = Instant::now() >= end;
            if last_look && last.is_none() {
                continue;
            }
            self.pump(end.saturating_duration_since(Instant::now()).min(self.pace.still))?;
        }
    }

    pub(super) fn answer(&mut self, label: &str, confirm: bool, most: Duration) -> Result<()> {
        if consents(label) && !confirm {
            return Err(Error::new(Code::NotPermitted, format!("'{label}' allows, buys or installs something: ask the user first, then call again with `confirm: true`. Nothing was pressed")));
        }
        let before = self.earlier();
        let Some((p, f)) = self.standing(&before, Instant::now() + most)? else {
            return Err(Error::new(Code::TargetNotFound, "No question or sheet was recognised in front, so nothing was pressed. If you see one, tap its button by `text`"));
        };
        let Some(b) = p.button(label).cloned() else {
            let twice = p.buttons.iter().filter(|b| vision::similarity(&b.label, label) >= 0.999).count() > 1;
            let (code, why) = if twice { (Code::AmbiguousTarget, "has more than one button") } else { (Code::TargetNotFound, "has no button") };
            return Err(Error::new(code, format!("What is in front {why} '{label}', so nothing was pressed. {}", told(&p))).closest(p.buttons.iter().map(|b| b.label.clone()).collect()));
        };
        let s = Spot::of(b.bounds, &f);
        self.basis = Some(Basis::Seen(f.clone()));
        self.arrive_at(s)?;
        self.press_at(s, false, |h, p| h.tap(p, 1))?;
        self.step_aside();
        // it has to be gone, or another one there
        let end = Instant::now() + GOES.max(most);
        let (mut looked, mut away, mut last_look) = (f.id(), false, false);
        loop {
            let g = self.now()?;
            if g.id() != looked {
                looked = g.id();
                match self.popup_in(&g, &before)? {
                    None => {
                        // not in the middle of its way out, and not while the next one is on its way in
                        away = true;
                        if self.moved.elapsed() >= self.pace.still && self.now()?.id() == looked {
                            self.notes.push(format!("Answered '{}': \"{}\" [{}]", b.label, shown(&p.text), names(&p)));
                            return Ok(());
                        }
                        looked = 0;
                    }
                    Some(q) if (away || !same(&p, &q)) && self.moved.elapsed() >= self.pace.still => {
                        self.notes.push(format!("Answered '{}': \"{}\". Now another one is there. {}", b.label, shown(&p.text), told(&q)));
                        return Ok(());
                    }
                    Some(_) => {}
                }
            }
            if last_look && self.now()?.id() == looked {
                return Err(not_confirmed(format!("'{}' was pressed once, and the question is still there. It may take no answer now. {}", b.label, told(&p))));
            }
            last_look = Instant::now() >= end;
            self.pump(self.pace.still)?;
        }
    }

    /// Names the question that stopped a step, which saves a look.
    pub(super) fn with_question(&mut self, e: Error) -> Error {
        let may = matches!(e.code, Code::TargetNotFound | Code::StaleFrame | Code::WaitTimeout | Code::AssertFailed | Code::NotConfirmed);
        if !may || e.detail.contains("In front: ") || self.u.may_look().is_err() || self.u.private.load(Relaxed) {
            return e;
        }
        let before = self.earlier();
        match self.now().and_then(|f| self.popup_in(&f, &before)) {
            Ok(Some(p)) => Error { detail: format!("{}. {}", e.detail.trim_end_matches('.'), told(&p)), ..e },
            _ => e,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_that_allow_or_buy_need_a_yes() {
        for l in ["Allow", "allow", "Allow Once", "Allow While Using App", "Allow Full Access", "Select Photos\u{2026}", "Buy", "Buy for $4.99", "Subscribe", "Install", "Erlauben", "Beim Verwenden der App erlauben", "Autoriser", "Permitir", "Kaufen", "\u{8bb8}\u{53ef}", "\u{8a31}\u{53ef}", "\u{5141}\u{8bb8}", "\u{421}\u{43c}\u{43e}\u{442}\u{440}"] {
            // the last ones are no such words, whatever they look like
            let plain = ["\u{8bb8}\u{53ef}", "\u{421}\u{43c}\u{43e}\u{442}\u{440}"].contains(&l);
            assert_eq!(consents(l), !plain, "{l}");
        }
        for l in ["Don\u{2019}t Allow", "Don't Allow", "Nicht erlauben", "Till\u{e5}t inte", "Not Now", "Cancel", "OK", "Delete", "Allowance", "Buyer details", "Close", ""] {
            assert!(!consents(l), "{l}");
        }
    }

    #[test]
    fn the_words_are_folded_already() {
        let (mut yes, mut no) = (0, 0);
        for l in WORDS.lines() {
            let w = l.strip_prefix('-').unwrap_or(l);
            assert_eq!(fold(w), w);
            assert_eq!(consents(w), !l.starts_with('-'), "{l}");
            if l.starts_with('-') { no += 1 } else { yes += 1 }
        }
        assert!(yes > 900 && no > 250, "{yes} {no}");
    }
}
