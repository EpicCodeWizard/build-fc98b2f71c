//! Typing, Return, and reading back what was typed.

use super::*;

/// The text is there, but every capital of it is small. Letters that only differ in size are left to the reader.
fn lost_shift(text: &str, lines: &[TextLine]) -> bool {
    let plain = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    let telling = text.chars().filter(|c| c.is_ascii_uppercase() && !"CIKOPSUVWXZ".contains(*c)).count();
    let all = plain(&lines.iter().map(|l| l.text.as_str()).collect::<String>());
    telling > 0 && !all.contains(&plain(text)) && all.contains(&plain(text).to_lowercase())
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
        self.settle()?;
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
        self.input(false, move |h| h.key(&key))
    }

    pub(super) fn type_text(&mut self, text: &str, verify: bool, sensitive: bool, submit: bool) -> Result<()> {
        self.not_locked()?;
        let before = self.now()?;
        self.typed_on = Some(before.clone());
        let parts: Vec<String> = text.replace("\r\n", "\n").split(['\n', '\r']).map(str::to_owned).collect();
        let last = parts.len() - 1;
        let typed = parts.into_iter().enumerate().try_for_each(|(i, part)| {
            if i > 0 {
                self.app_still_shows()?;
            }
            if !part.is_empty() {
                self.u.typed.store(true, Relaxed);
                self.input(true, move |h| h.text(&part)).map_err(|e| if i > 0 { Error { detail: format!("{}. The {i} lines before it are typed", e.detail.replace("Nothing was typed.", "").trim_end_matches(['.', ' '])), ..e } } else { e })?;
                self.cause = Cause::Text;
            }
            // each line break is a Return, and a question can come up before any of them
            if i == last {
                return Ok(());
            }
            self.app_still_shows()?;
            self.press_return("return", Some(&before))
        });
        typed.map_err(|mut e| {
            if sensitive {
                e.detail = if e.code == Code::UntypableText { "The text has characters this keyboard layout can't type".into() } else { e.detail };
                e.closest.clear();
            }
            e
        })?;
        self.cause = Cause::Text;
        self.typed_in_spotlight(text)?;
        if verify {
            self.settle()?;
            let f = self.now()?;
            if lost_shift(text, &self.lines(&f)?) {
                self.renew_keys()?;
            } else {
                let note = self.verify(&before, text, sensitive)?;
                self.notes.extend(note);
            }
        }
        if submit {
            self.press_return("return", Some(&before))?;
        }
        Ok(())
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
