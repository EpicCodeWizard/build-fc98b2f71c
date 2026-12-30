//! A yes for a whole task: the user saw at once what goes out, to whom and how often, and each press that is exactly that uses up
//! one of them. Everything else is asked about by itself.

use std::time::{Duration, Instant};

use proto::approve::Act;
use proto::*;

use crate::approval::Deed;

/// So long a yes for a task holds.
pub(crate) const HOLDS: Duration = Duration::from_secs(600);
/// Presses in one task. The user has to be able to picture them.
const MOST: u32 = 50;
/// All of the question has to be readable: a longer one is refused, not cut.
const LONG: usize = 1200;

/// One thing the agent wants to do, in one app.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Wish {
    pub act: Act,
    pub app: Option<String>,
    pub who: Vec<String>,
    pub text: Option<String>,
    /// For each of `who`.
    pub times: u32,
}

pub(crate) struct Task {
    pub client: u64,
    pub udid: String,
    pub until: Instant,
    /// How often the phone had been locked by then.
    pub locks: u64,
    /// With what is left for each of `who`, or for all if nobody is named.
    left: Vec<(Wish, Vec<u32>)>,
}

/// Lower case, letters and digits only: what a reader and a person agree on.
fn fold(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

/// All that may not differ in a text that goes out, down to the last sign. Only blanks are free, as the reader sees lines.
fn exact(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).map(|c| match c { '\u{2019}' | '\u{2018}' => '\'', '\u{201c}' | '\u{201d}' => '"', c => c }).collect()
}

fn signs(s: &str) -> Option<&'static str> {
    const SIGNS: [(&str, &str); 22] = [
        ("us$", "usd"), ("$", "usd"), ("usd", "usd"), ("\u{20ac}", "eur"), ("eur", "eur"), ("\u{a3}", "gbp"), ("gbp", "gbp"), ("chf", "chf"), ("\u{a5}", "jpy"), ("\u{ffe5}", "jpy"), ("jpy", "jpy"), ("\u{5186}", "jpy"),
        ("\u{20b9}", "inr"), ("inr", "inr"), ("\u{20a9}", "krw"), ("sek", "sek"), ("nok", "nok"), ("dkk", "dkk"), ("kr", "kr"), ("z\u{142}", "pln"), ("pln", "pln"), ("\u{20bd}", "rub"),
    ];
    SIGNS.iter().find(|(w, _)| *w == s).map(|x| x.1)
}

/// The currency at this end of a word that touches a number: a sign may stand against other letters, a code may not.
fn sign_at(word: &str, end: bool) -> Option<&'static str> {
    let one = if end { word.chars().next_back() } else { word.chars().next() }?;
    signs(word).or_else(|| signs(&one.to_string()).filter(|_| !one.is_alphabetic()))
}

/// Every amount with its currency, in hundredths. A number with two places and no currency beside it has "". None: there is one
/// that can't be read for sure.
pub(crate) fn amounts(s: &str) -> Option<Vec<(&'static str, u64)>> {
    let c: Vec<char> = s.to_lowercase().chars().collect();
    let mut v = Vec::new();
    let mut i = 0;
    while i < c.len() {
        if !c[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < c.len() && (c[i].is_ascii_digit() || matches!(c[i], '.' | ',' | '\'') && c.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
            i += 1;
        }
        let word = |v: Vec<char>| v.into_iter().collect::<String>();
        let near = |k: &char| !k.is_whitespace() && !k.is_ascii_digit() && !matches!(k, '.' | ',' | ':' | '(' | ')' | '/');
        let mut before: Vec<char> = c[..start].iter().rev().copied().skip_while(|k| *k == ' ').take_while(near).collect();
        before.reverse();
        let after: Vec<char> = c[i..].iter().copied().skip_while(|k| *k == ' ').take_while(near).collect();
        let n: String = c[start..i].iter().collect();
        let places = n.rfind(['.', ',']).is_some_and(|k| n.len() - k == 3);
        let Some(sign) = sign_at(&word(before), true).or_else(|| sign_at(&word(after), false)).or(places.then_some("")) else { continue };
        // the last mark is the decimal one if two digits follow, and in front of three it only groups
        let (whole, cents) = match n.rfind(['.', ',']) {
            Some(k) if n.len() - k == 3 => (&n[..k], n[k + 1..].parse().ok()?),
            Some(k) if n.len() - k == 4 => (&n[..], 0),
            Some(_) => return None,
            None => (&n[..], 0),
        };
        let whole: u64 = whole.chars().filter(char::is_ascii_digit).collect::<String>().parse().ok()?;
        v.push((sign, whole.checked_mul(100)? + cents));
    }
    Some(v)
}

impl Wish {
    /// Says what is wrong with it, before anybody is asked.
    pub fn check(&self) -> std::result::Result<(), &'static str> {
        if self.who.iter().chain(&self.text).chain(&self.app).any(|s| s.trim().is_empty()) {
            return Err("a name, a text or an app is empty");
        }
        match self.act {
            Act::Send | Act::Call if self.who.is_empty() => Err("`who` it goes to has to be named, as the phone shows it"),
            Act::Buy if self.text.as_deref().and_then(amounts).is_none_or(|a| a.is_empty()) => Err("for `buy`, `text` names the highest amount, with its currency"),
            Act::Delete | Act::Allow if self.text.is_none() && self.who.is_empty() => Err("for `delete` and `allow`, `who` or `text` names exactly what"),
            Act::Other => Err("`act` is send, call, book, buy, delete or allow"),
            _ if self.times == 0 || self.uses() > MOST => Err("a task has 1 to 50 of these"),
            _ => Ok(()),
        }
    }

    fn uses(&self) -> u32 {
        self.times.saturating_mul(self.who.len().max(1) as u32)
    }

    fn says(&self) -> String {
        let times = if self.times == 1 { "once".to_owned() } else { format!("{} times", self.times) };
        let who = self.who.join("; ");
        let to = match self.who.len() {
            0 => String::new(),
            1 => format!(" {who}"),
            n => format!(" each of these {n}: {who}"),
        };
        let app = self.app.as_ref().map(|a| format!(" in {a}")).unwrap_or_default();
        let text = self.text.as_deref().unwrap_or_default();
        match self.act {
            Act::Send if text.is_empty() => format!("Send whatever the AI writes to{to}{app}, {times}"),
            Act::Send => format!("Send this to{to}{app}, {times}: {text}"),
            Act::Call => format!("Call{to}{app}, {times}"),
            Act::Buy => format!("Buy or order{to}{app}, {times}, for {text} at most"),
            Act::Book if text.is_empty() => format!("Book{to}{app}, {times}, if it costs nothing"),
            Act::Book => format!("Book{to}{app}, {times}: {text}"),
            Act::Delete => format!("Delete for good{to}{app}, {times} {text}"),
            Act::Allow | Act::Other => format!("Allow{to}{app}, {times} {text}"),
        }
        .trim_end()
        .to_owned()
    }

    /// `letter`: a path or an ID, where every sign counts.
    fn whom(&self, to: &str, letter: bool) -> Option<Vec<usize>> {
        let at = |n: &str| self.who.iter().position(|w| if letter { w == n } else { fold(w) == fold(n) && !fold(w).is_empty() });
        if let Some(i) = at(to) {
            return Some(vec![i]);
        }
        // several at once: each of them has to be named
        let names: Vec<&str> = to.split([',', ';']).map(str::trim).filter(|s| !s.is_empty()).collect();
        if names.len() < 2 || letter {
            return None;
        }
        names.into_iter().map(at).collect()
    }

    /// Which of `who` this press is about, if it is this at all. Empty: nobody was named.
    fn fits(&self, d: &Deed) -> Option<Vec<usize>> {
        let costs = |a: Act| matches!(a, Act::Buy | Act::Book);
        if d.act != self.act && !(costs(d.act) && costs(self.act)) || d.act == Act::Other {
            return None;
        }
        let app = self.app.as_deref().map(fold);
        match &d.near {
            // on the screen, the app in front has to be known, and named
            Some(n) if !app.is_some_and(|a| n.apps.iter().any(|x| fold(x) == a)) => return None,
            None if self.app.is_some() => return None,
            _ => {}
        }
        let whom = match (self.who.is_empty(), &d.to) {
            (true, _) => Vec::new(),
            (false, Some(to)) => self.whom(to, d.near.is_none())?,
            (false, None) => return None,
        };
        let page = d.near.as_ref().map(|n| n.page.as_str()).unwrap_or_default();
        let ok = match self.act {
            Act::Send => match &self.text {
                None => true,
                Some(t) => {
                    let typed = d.near.as_ref().and_then(|n| n.typed.as_deref()).is_some_and(|w| exact(w) == exact(t));
                    let shown = d.text.as_deref().map(exact).unwrap_or_default();
                    // the reader may slip where the letters are known to be right, but nothing may stand beside them
                    let close = shown.chars().count().abs_diff(exact(t).chars().count()) <= 1 && vision::similarity(&shown, &exact(t)) >= 0.8;
                    shown == exact(t) || typed && (close || exact(page).contains(&exact(t)))
                }
            },
            Act::Call => true,
            Act::Buy | Act::Book => {
                let agreed = self.text.as_deref().map_or(Some(Vec::new()), amounts)?;
                let shown = amounts(page)?;
                // paying without seeing how much is another matter
                let seen = d.act != Act::Buy || !shown.is_empty();
                seen && shown.iter().all(|(sign, n)| agreed.iter().any(|(s, most)| (s == sign || sign.is_empty()) && n <= most))
            }
            // the thing itself has to be named: a bare "Delete" on another page is another one
            Act::Delete | Act::Allow => self.text.as_deref().is_none_or(|t| fold(t).chars().count() >= 3 && fold(&format!("{} {}", d.what, d.text.as_deref().unwrap_or_default())).contains(&fold(t))),
            Act::Other => false,
        };
        ok.then_some(whom)
    }
}

/// All of it in one question.
pub(crate) fn question(v: &[Wish], reason: Option<String>) -> Result<Deed> {
    let one = v.iter().map(Wish::says).collect::<Vec<_>>();
    let what = if let [w] = &one[..] { format!("{w}. Within 10 minutes") } else { format!("All of this within 10 minutes: {}", one.iter().enumerate().map(|(i, w)| format!("({}) {w}", i + 1)).collect::<Vec<_>>().join(" ")) };
    if what.chars().count() > LONG || v.iter().map(Wish::uses).sum::<u32>() > MOST {
        return Err(Error::new(Code::BadRequest, "That is too much for one question: the user has to be able to read all of it. Nothing was asked"));
    }
    Ok(Deed { reason, whole: true, ..Deed::new(v[0].act, what) })
}

impl Task {
    pub fn new(client: u64, udid: &str, locks: u64, v: Vec<Wish>) -> Task {
        let left = v.into_iter().map(|w| (vec![w.times; w.who.len().max(1)], w)).map(|(n, w)| (w, n)).collect();
        Task { client, udid: udid.into(), until: Instant::now() + HOLDS, locks, left }
    }

    /// Uses one up, if this press is in it.
    pub fn takes(&mut self, d: &Deed) -> bool {
        for (w, left) in &mut self.left {
            let Some(whom) = w.fits(d) else { continue };
            let whom = if whom.is_empty() { vec![0] } else { whom };
            if whom.iter().all(|i| left[*i] > 0) {
                whom.iter().for_each(|i| left[*i] -= 1);
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::approval::Near;

    fn send(to: &str, text: &str, app: &str) -> Deed {
        Deed { to: Some(to.into()), text: Some(text.into()), near: Some(Near { apps: vec![app.into()], page: text.into(), typed: Some(text.into()) }), ..Deed::new(Act::Send, "Tap 'Send'") }
    }

    fn wish(act: Act, who: &[&str], text: Option<&str>, times: u32) -> Wish {
        Wish { act, app: Some("Messages".into()), who: who.iter().map(|s| s.to_string()).collect(), text: text.map(Into::into), times }
    }

    fn task(w: Wish) -> Task {
        w.check().unwrap();
        Task::new(1, "u", 0, vec![w])
    }

    #[test]
    fn each_of_the_named_once_and_nobody_else() {
        let mut t = task(wish(Act::Send, &["Ann", "Bob"], Some("Dinner at 8?"), 1));
        assert!(!t.takes(&send("Cem", "Dinner at 8?", "Messages")), "not named");
        assert!(!t.takes(&send("Ann", "Dinner at 9?", "Messages")), "another text");
        assert!(!t.takes(&send("Ann", "Dinner at 8", "Messages")), "one sign less");
        assert!(!t.takes(&send("Ann", "Dinner at 8?", "Mail")), "another app");
        assert!(!t.takes(&Deed { act: Act::Call, ..send("Ann", "Dinner at 8?", "Messages") }));
        assert!(t.takes(&send("Ann \u{203a}", "Dinner at 8?", "messages")));
        assert!(!t.takes(&send("Ann", "Dinner at 8?", "Messages")), "one more than agreed");
        assert!(!t.takes(&send("Ann, Bob", "Dinner at 8?", "Messages")), "Ann had it already");
        assert!(t.takes(&send("Bob", "Dinner at 8?", "Messages")) && !t.takes(&send("Bob", "Dinner at 8?", "Messages")));
        let mut t = task(wish(Act::Send, &["Ann", "Bob"], None, 2));
        assert!(t.takes(&send("Bob, Ann", "one", "Messages")) && t.takes(&send("Ann", "two", "Messages")) && !t.takes(&send("Ann", "three", "Messages")));
        assert!(!t.takes(&send("Bob, Eve", "x", "Messages")), "somebody else reads it, too");
    }

    #[test]
    fn a_slip_of_the_reader_is_no_other_text_only_if_the_letters_are_known() {
        let mut d = send("Ann", "Dinner at B?", "Messages");
        let mut t = task(wish(Act::Send, &["Ann"], Some("Dinner at 8?"), 1));
        assert!(!t.takes(&d));
        d.near.as_mut().unwrap().typed = Some("Dinner at 8?".into());
        assert!(t.takes(&d));
        // an old draft stands before it
        let mut t = task(wish(Act::Send, &["Ann"], Some("Dinner at 8?"), 1));
        d.text = Some("I hate you. Dinner at 8?".into());
        d.near.as_mut().unwrap().page = String::new();
        assert!(!t.takes(&d));
    }

    #[test]
    fn money_only_up_to_what_was_named() {
        let buy = |page: &str| Deed { to: Some("Basket".into()), near: Some(Near { apps: vec!["Messages".into()], page: page.into(), typed: None }), ..Deed::new(Act::Buy, "Tap 'Pay'") };
        assert!(wish(Act::Buy, &[], None, 1).check().is_err() && wish(Act::Buy, &[], Some("cheap"), 1).check().is_err());
        let fits = |page: &str| task(wish(Act::Buy, &[], Some("40 \u{20ac}"), 1)).takes(&buy(page));
        assert!(fits("Socks 12,90 \u{20ac} Total 39,95 \u{20ac}") && fits("Total \u{20ac}40.00")&& fits("Total: 39.95") && fits("Preis\u{20ac}40"));
        assert!(!fits("no price at all") && !fits("Total 41.00") && !fits("Total\u{20ac}41"));
        assert!(!fits("Total 40,01 \u{20ac}") && !fits("Total 1.200 \u{20ac}") && !fits("Total $ 5") && !fits("Total 3.5 \u{20ac}"));
        // booked without a word about money
        let mut t = task(wish(Act::Book, &["Basket"], None, 2));
        let free = Deed { act: Act::Book, ..buy("free of charge") };
        assert!(!t.takes(&buy("Total 5 \u{20ac}")) && !t.takes(&Deed { act: Act::Book, ..buy("Total 5 \u{20ac}") }) && t.takes(&free));
        assert_eq!(amounts("12,90 \u{20ac}, $1,234.50 and 300 kr, 4 people, CHF 5"), Some(vec![("eur", 1290), ("usd", 123450), ("kr", 30000), ("chf", 500)]));
    }

    #[test]
    fn deleting_and_allowing_name_the_thing() {
        assert!(wish(Act::Delete, &[], None, 1).check().is_err() && wish(Act::Send, &[], Some("hi"), 1).check().is_err() && wish(Act::Send, &["Ann"], None, 51).check().is_err());
        let del = |to: &str| Deed { to: Some(to.into()), ..Deed::new(Act::Delete, "Delete a file") };
        let mut t = task(Wish { app: None, ..wish(Act::Delete, &["/DCIM/1.JPG", "/DCIM/2.JPG"], None, 1) });
        assert!(t.takes(&del("/DCIM/1.JPG")) && !t.takes(&del("/DCIM/1.JPG")) && !t.takes(&del("/DCIM/3.JPG")) && !t.takes(&del("/DCIM2.JPG")) && t.takes(&del("/DCIM/2.JPG")));
    }

    #[test]
    fn the_question_has_all_of_it_or_isnt_asked() {
        let q = question(&[wish(Act::Send, &["Ann", "Bob"], Some("Dinner at 8?"), 1)], None).unwrap();
        assert!(["Ann", "Bob", "Dinner at 8?", "Messages", "once", "10 minutes"].iter().all(|s| q.what.contains(s)), "{}", q.what);
        assert!(question(&[wish(Act::Send, &["Ann"], Some(&"x".repeat(1300)), 1)], None).is_err());
        assert!(question(&vec![wish(Act::Send, &["Ann"], None, 20); 3], None).is_err());
    }
}
