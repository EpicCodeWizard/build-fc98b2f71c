//! Typing, Return, and reading back what was typed.

use super::*;

/// The text is there, but every capital of it is small. Letters that only differ in size are left to the reader.
fn lost_shift(text: &str, lines: &[TextLine]) -> bool {
    let plain = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    let telling = text.chars().filter(|c| c.is_ascii_uppercase() && !"CIKOPSUVWXZ".contains(*c)).count();
    let all = plain(&lines.iter().map(|l| l.text.as_str()).collect::<String>());
    telling > 0 && !all.contains(&plain(text)) && all.contains(&plain(text).to_lowercase())
}

/// The lines from the `n`th on.
pub(super) fn rest_of(text: &str, n: usize) -> String {
    text.replace("\r\n", "\n").split(['\n', '\r']).skip(n).collect::<Vec<_>>().join("\n")
}

/// A text that may be wrong is not sent off.
fn held_back(doubt: String) -> Error {
    Error::new(Code::NotConfirmed, format!("{doubt}. Return was not pressed: if the text in the image is right, press it with `key`"))
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The first words that differ.
pub(super) fn first_difference(want: &str, got: &str) -> Option<(String, String)> {
    let (mut a, mut b) = (want.split(' '), got.split(' '));
    loop {
        match (a.next(), b.next()) {
            (None, None) => return None,
            (x, y) if x == y => {}
            (x, y) => return Some((x.unwrap_or("nothing").into(), y.unwrap_or("nothing").into())),
        }
    }
}

impl Exec<'_> {
    /// Return takes the preferred button of a question, whatever that is. So it is only pressed when none has come up since
    /// `known`, a picture from before. A gap of some hundredths of a second stays.
    pub(super) fn press_return(&mut self, key: &str, known: Option<&Frame>) -> Result<()> {
        if self.u.spotlight.load(Relaxed) && self.u.bad_link.load(Relaxed) {
            return Err(Error::new(Code::NotPermitted, "The link in Spotlight can call, write to somebody or start something in an app, so Return was not pressed. `open_url` says what it can do with it"));
        }
        self.settle()?;
        self.prove_live_for_return()?;
        let f = self.now()?;
        let size = |f: &Frame| (size_of(f).0 as f32, size_of(f).1 as f32);
        let asks = question(&self.lines(&f)?, size(&f));
        if asks != Some(Question::Trust)
            && let Some(p) = self.came_up(known)?
        {
            return Err(Error::new(Code::Interrupted, format!("A question came up, and Return could answer it. It was not pressed. {}", super::answer::told(&p))));
        }
        if let Some(q) = asks {
            // a page can have such buttons of its own
            let before = match known {
                Some(k) => question(&self.lines(k)?, size(k)),
                None => None,
            };
            if q == Question::Trust || before.is_none() {
                return Err(Error::new(Code::Interrupted, "A question seems to have come up on the screen, and Return could answer it. It was not pressed: look at the image"));
            }
        }
        let key = key.to_owned();
        // with Cmd or Ctrl it sends in every editor that knows it
        let plain = plan::Key::of(&key).is_return() && !plan::Key::of(&key).commands();
        self.touch = if plain { Touch::Return } else { Touch::Mails };
        self.input(false, move |h| h.key(&key))
    }

    /// A picture from before for `press_return`: the one of now if nothing asks on it, else one that the agent has or that was taken
    /// before the last input, if the same asks there already. None: it came up since, by the tap before the typing for example.
    pub(super) fn asked_before(&mut self, now: &Frame) -> Result<Option<Frame>> {
        let size = |f: &Frame| (size_of(f).0 as f32, size_of(f).1 as f32);
        let lines = self.lines(now)?;
        let (box_now, asks) = (vision::popup(&now.planes(), &lines, None), question(&lines, size(now)));
        if box_now.is_none() && asks.is_none() || self.sight.last().is_some_and(|s| vision::still(s.thumb(), Thumb::of(&**now))) {
            return Ok(Some(now.clone()));
        }
        let given = self.sight.last().and_then(|s| self.u.eyes.recent(s.frame));
        for old in [given, self.prior.clone()].into_iter().flatten().filter(|b| size_of(b) == size_of(now)) {
            let had = self.lines(&old)?;
            let there = match &box_now {
                Some(p) => vision::popup(&old.planes(), &had, None).is_some_and(|o| o.bounds.iou(&p.bounds) > 0.8 && o.text == p.text),
                None => question(&had, size(&old)).is_some(),
            };
            if there {
                return Ok(Some(old));
            }
        }
        Ok(None)
    }

    /// Before the first letter. With `returns` a Return follows, and it would answer whatever asks by then. Gives the picture to
    /// compare with.
    pub(super) fn may_type(&mut self, now: &Frame, returns: bool) -> Result<Option<Frame>> {
        // our own actions left an app in front, and it has ended: the letters would open Spotlight, and Return its first hit
        if lock(&self.u.app).is_some() && self.u.home_shows(now)? == Some(true) {
            return Err(Error::new(Code::StaleFrame, "The app that was in front has ended or was left, and the Home Screen shows, where typing opens Spotlight. Nothing was typed. Open the app again"));
        }
        let known = self.asked_before(now)?;
        if returns && known.is_none() {
            return Err(Error::new(Code::Interrupted, "A question came up since the last image, and Return would answer it. Nothing was typed: look at the image"));
        }
        Ok(known.or_else(|| self.prior.clone()))
    }

    /// Letters that were not meant for Spotlight can have opened it. Its first hit may be a contact, which Return calls.
    fn no_new_spotlight(&mut self, on_purpose: bool) -> Result<()> {
        if on_purpose || !self.u.spotlight.load(Relaxed) {
            return Ok(());
        }
        self.settle_for(self.pace.launch)?;
        if matches!(self.whether_it_opened()?.1, Part::All) {
            return Ok(());
        }
        Err(Error::new(Code::NotPermitted, "The text went into Spotlight, where Return opens the first result, and that can be a contact. Return was not pressed. If Spotlight is meant, call `spotlight` first; an app is opened with `open_app`"))
    }

    pub(super) fn type_text(&mut self, text: &str, verify: bool, sensitive: bool, submit: bool) -> Result<()> {
        self.not_locked()?;
        let before = self.now()?;
        let parts: Vec<String> = text.replace("\r\n", "\n").split(['\n', '\r']).map(str::to_owned).collect();
        let last = parts.len() - 1;
        let returns = submit || last > 0;
        let known = self.may_type(&before, returns)?;
        self.typed_on = known.clone();
        let on_purpose = self.u.spotlight.load(Relaxed);
        let link = crate::address::kept_from(text);
        if let Some(e) = link.clone().filter(|_| returns && on_purpose) {
            return Err(e);
        }
        self.ask_for_row(&Left::typed(&parts, submit, sensitive, None))?;
        let typed = parts.iter().enumerate().try_for_each(|(i, part)| {
            let part = part.clone();
            if i > 0 {
                self.app_still_shows()?;
                self.row_goes_on(&parts[i..], submit, sensitive)?;
            }
            if !part.is_empty() {
                self.u.typed.store(true, Relaxed);
                self.note_typed(&part, sensitive);
                self.type_out(&part, (0, part.chars().count())).map_err(|e| if i > 0 { Error { detail: format!("{}. The {i} lines before it are typed", e.detail.replace("Nothing was typed.", "").trim_end_matches(['.', ' '])), ..e } } else { e })?;
                self.cause = Cause::Text;
            }
            // each line break is a Return, and a question can come up before any of them
            if i == last {
                return Ok(());
            }
            self.app_still_shows()?;
            self.no_new_spotlight(on_purpose)?;
            if verify && !parts[i].trim().is_empty()
                && let Some(doubt) = self.doubt(&before, &parts[i], sensitive)?
            {
                return Err(held_back(doubt));
            }
            self.return_then(&rest_of(text, i + 1), submit, sensitive, known.as_ref())
        });
        self.u.bad_link.store(link.is_some() && self.u.spotlight.load(Relaxed), Relaxed);
        typed.map_err(|mut e| {
            if sensitive {
                e.detail = if e.code == Code::UntypableText { "The text has characters this keyboard layout can't type".into() } else { e.detail };
                e.closest.clear();
            }
            e
        })?;
        self.cause = Cause::Text;
        if !submit {
            self.last_line()?;
        }
        self.typed_in_spotlight(text)?;
        if verify {
            // lines that a Return may have sent were looked at before it
            let part = if last > 0 { parts[last].as_str() } else { text };
            let doubt = if part.trim().is_empty() { None } else { self.doubt(&before, part, sensitive)? };
            match doubt {
                Some(d) if submit => return Err(held_back(d)),
                d => self.notes.extend(d),
            }
        }
        if submit {
            self.no_new_spotlight(on_purpose)?;
            self.return_then("", false, sensitive, known.as_ref())?;
        }
        Ok(())
    }

    /// The next line of several under one yes: the Return before it may have led to another page, and nothing is typed there.
    pub(super) fn row_goes_on(&mut self, parts: &[String], submit: bool, sensitive: bool) -> Result<()> {
        if !self.of_a_row() {
            return Ok(());
        }
        let text = if sensitive { String::new() } else { parts.join("\n") };
        self.rest = vec![Action { ask: self.wish.clone(), ..Do::Type { text, verify: false, sensitive, newlines: true, submit, into: None, replace: false, code_from: None, confirm: false }.into() }];
        self.row_holds(&Left::typed(parts, submit, sensitive, None))?;
        self.rest.clear();
        Ok(())
    }

    /// Return within a step. Should the call end while the user is asked about it, what is left of the step is this Return and
    /// `rest`: what was typed already is not typed again.
    pub(super) fn return_then(&mut self, rest: &str, submit: bool, sensitive: bool, known: Option<&Frame>) -> Result<()> {
        // with the agent's wish to have the user asked, or `resume` would press it without
        self.rest = vec![Action { ask: self.wish.clone(), ..Do::Key { keys: "return".into(), times: None }.into() }];
        if !rest.is_empty() || submit {
            // a sensitive text is not kept, and `resume` says so
            let text = if sensitive { String::new() } else { rest.to_owned() };
            let ask = self.wish.clone().filter(|_| submit || rest.contains('\n'));
            let what = |text| Do::Type { text, verify: false, sensitive, newlines: true, submit, into: None, replace: false, code_from: None, confirm: false };
            if self.of_a_row() && !sensitive {
                // one step, as one question is about all of it
                self.rest = vec![Action { ask: self.wish.clone(), ..what(format!("\n{text}")).into() }];
            } else {
                self.rest.push(Action { ask, ..what(text).into() });
            }
        }
        let lines: Vec<String> = std::iter::once("").chain(rest.split('\n')).map(str::to_owned).collect();
        self.row_holds(&Left::typed(&lines, submit, sensitive, None))?;
        self.press_return("return", known)?;
        self.row_sent(rest.is_empty() && !submit);
        self.typed_on_a_new_line();
        self.rest.clear();
        Ok(())
    }

    /// What speaks against `text` having arrived as it was typed.
    fn doubt(&mut self, before: &Frame, text: &str, sensitive: bool) -> Result<Option<String>> {
        self.settle()?;
        let f = self.now()?;
        if lost_shift(text, &self.lines(&f)?) {
            self.renew_keys()?;
            return Ok(self.notes.pop());
        }
        self.verify(before, text, sensitive)
    }

    /// Reads what changed on the screen since `before` and compares it with what was typed. Never types.
    pub(super) fn verify(&mut self, before: &Frame, text: &str, sensitive: bool) -> Result<Option<String>> {
        let f = self.now()?;
        let lines = self.lines(&f)?;
        let want = squash(text);
        if squash(&lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" ")).contains(&want) {
            return Ok(None);
        }
        // what changed since is the field, and all that follows the typing, such as results under a search field
        let new = changes(Thumb::of(&**before), &*f, &self.path).unwrap_or_default();
        let touched: Vec<&str> = lines.iter().filter(|l| new.iter().any(|r| !r.intersect(&l.bounds).is_empty())).map(|l| l.text.as_str()).collect();
        let whole = squash(&touched.join(" "));
        if whole.contains(&want) {
            return Ok(None);
        }
        // the one that is meant to be it looks like it; a long text fills lines of its own
        let like = |s: &str| vision::similarity(&squash(s), &want);
        let got = touched.iter().map(|s| squash(s)).chain([whole.clone()]).max_by(|a, b| like(a).total_cmp(&like(b))).unwrap_or_default();
        if like(&got) < 0.6 {
            return Ok(Some("The typed text could not be confirmed: no line on the screen reads like it. Look at the image. It was not typed again".into()));
        }
        Ok(Some(match first_difference(&want, &got) {
            _ if sensitive => "The typed text does not read back the same. It was not typed again".into(),
            // digits, and runs like a MAC address, are where the reader itself errs
            Some((a, b)) if [&a, &b].iter().any(|w| w.chars().any(|c| c.is_ascii_digit())) => {
                "The typed text could not be confirmed: it has digits, which are easily misread. Check them in the image or with `zoom`. It was not typed again".into()
            }
            Some((a, b)) => format!("The typed text reads back differently, first at '{a}', which reads '{b}'. It was not typed again"),
            None => return Ok(None),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_names_the_first_word_that_differs() {
        assert_eq!(first_difference("a b c", "a b c"), None);
        assert_eq!(first_difference("teh cat", "the cat"), Some(("teh".into(), "the".into())));
        assert_eq!(first_difference("a b", "a"), Some(("b".into(), "nothing".into())));
        assert_eq!(squash(" a \n b "), "a b");
    }
}
