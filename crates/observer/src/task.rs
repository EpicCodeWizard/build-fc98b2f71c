//! A yes for a whole task: the user saw at once what goes out, to whom and how often, and each press that is exactly that uses up
//! one of them. Everything else is asked about by itself.

use std::time::{Duration, Instant};

use proto::approve::Act;
use proto::*;

use crate::approval::{Deed, Thing};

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

/// All that may not differ in a text that goes out, down to the last sign. Only where a line ends is free.
fn exact(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").chars().map(|c| match c { '\u{2019}' | '\u{2018}' => '\'', '\u{201c}' | '\u{201d}' => '"', c => c }).collect()
}

/// The one table of currencies, for amounts and for whether a page is about money at all.
fn signs(s: &str) -> Option<&'static str> {
    const SIGNS: &[(&str, &str)] = &[
        ("us$", "usd"), ("$", "usd"), ("usd", "usd"), ("\u{20ac}", "eur"), ("eur", "eur"), ("\u{a3}", "gbp"), ("gbp", "gbp"), ("chf", "chf"), ("\u{a5}", "jpy"), ("\u{ffe5}", "jpy"), ("jpy", "jpy"), ("\u{5186}", "jpy"),
        ("\u{20b9}", "inr"), ("inr", "inr"), ("\u{20a9}", "krw"), ("sek", "sek"), ("nok", "nok"), ("dkk", "dkk"), ("kr", "kr"), ("z\u{142}", "pln"), ("pln", "pln"), ("\u{20bd}", "rub"),
        ("\u{20ba}", "try"), ("tl", "try"), ("\u{20b4}", "uah"), ("uah", "uah"), ("\u{20aa}", "ils"), ("ils", "ils"), ("\u{e3f}", "thb"), ("thb", "thb"), ("k\u{10d}", "czk"), ("czk", "czk"), ("rub", "rub"),
        ("\u{440}\u{443}\u{431}", "rub"), ("\u{440}\u{443}\u{431}\u{43b}\u{44c}", "rub"), ("\u{440}\u{443}\u{431}\u{43b}\u{44f}", "rub"), ("\u{440}\u{443}\u{431}\u{43b}\u{435}\u{439}", "rub"), ("\u{433}\u{440}\u{43d}", "uah"), ("\u{43b}\u{432}", "bgn"), ("bgn", "bgn"),
        ("\u{434}\u{438}\u{43d}", "rsd"), ("rsd", "rsd"), ("\u{434}\u{435}\u{43d}", "mkd"), ("mkd", "mkd"), ("\u{20b8}", "kzt"), ("kzt", "kzt"), ("\u{20be}", "gel"), ("gel", "gel"),
        ("euro", "eur"), ("euros", "eur"), ("dollar", "usd"), ("dollars", "usd"), ("franken", "chf"), ("fr", "chf"), ("francs", "chf"), ("pound", "gbp"), ("pounds", "gbp"), ("yen", "jpy"),
        ("cad", "cad"), ("aud", "aud"), ("nzd", "nzd"), ("sgd", "sgd"), ("hkd", "hkd"), ("hk$", "hkd"), ("twd", "twd"), ("nt$", "twd"), ("mxn", "mxn"), ("brl", "brl"), ("r$", "brl"), ("ars", "ars"), ("clp", "clp"), ("cop", "cop"), ("pen", "pen"),
        ("zar", "zar"), ("ngn", "ngn"), ("kes", "kes"), ("ksh", "kes"), ("egp", "egp"), ("mad", "mad"), ("aed", "aed"), ("sar", "sar"), ("qar", "qar"), ("kwd", "kwd"), ("pkr", "pkr"), ("bdt", "bdt"), ("lkr", "lkr"), ("rs", "rs"), ("npr", "npr"),
        ("idr", "idr"), ("rp", "idr"), ("myr", "myr"), ("rm", "myr"), ("php", "php"), ("\u{20b1}", "php"), ("vnd", "vnd"), ("\u{20ab}", "vnd"), ("\u{111}", "vnd"), ("cny", "cny"), ("rmb", "cny"), ("\u{5143}", "cny"), ("krw", "krw"), ("\u{c6d0}", "krw"),
        ("huf", "huf"), ("ft", "huf"), ("ron", "ron"), ("lei", "ron"), ("isk", "isk"),
    ];
    SIGNS.iter().find(|(w, _)| *w == s).map(|x| x.1)
}

/// Signs of money, known to [`signs`] or not.
fn is_sign(c: char) -> bool {
    matches!(c, '$' | '\u{a2}'..='\u{a5}' | '\u{58f}' | '\u{60b}' | '\u{9f2}' | '\u{9f3}' | '\u{af1}' | '\u{bf9}' | '\u{e3f}' | '\u{17db}' | '\u{20a0}'..='\u{20cf}' | '\u{fdfc}' | '\u{fe69}' | '\u{ff04}' | '\u{ffe0}' | '\u{ffe1}' | '\u{ffe5}' | '\u{ffe6}')
}

/// Whether an amount with its currency is in it, also one that can't be compared.
pub(crate) fn has_money(s: &str) -> bool {
    // currencies that are words of other kinds as well, such as "6 ft"
    const WORDS: [&str; 13] = ["pen", "cop", "mad", "ars", "ft", "fr", "rm", "cad", "php", "ron", "lei", "pound", "pounds"];
    s.chars().any(|c| c.is_ascii_digit()) && (s.contains(is_sign) || s.to_lowercase().split(|c: char| !c.is_alphabetic()).any(|w| w == "\u{5186}" || !WORDS.contains(&w) && signs(w).is_some()))
}

/// `part` stands in `all` as whole words: "1.JPG" is neither in "11.JPG" nor in "IMG_1.JPG", and not in "Garden 1.JPG" where that
/// is quoted as one name.
fn has_words(all: &str, part: &str) -> bool {
    let words = |s: &str| {
        let v = s.to_lowercase();
        let v = v.split(|c: char| !c.is_alphanumeric() && !matches!(c, '.' | '_' | '-')).map(|w| w.trim_matches(['.', '_', '-']).to_owned());
        v.filter(|w| !w.is_empty()).collect::<Vec<_>>()
    };
    let part = words(part);
    // more than one thing: "Ann and Bob"
    // Dutch for "or"
    let english = all.split_whitespace().any(|w| matches!(&*w.to_lowercase(), "delete" | "remove" | "erase" | "clear" | "your" | "sure"));
    let joins = |w: Option<&str>| w.is_some_and(|w| !(english && w == "of") && matches!(&*w.to_lowercase(), "," | "&" | "+" | "and" | "und" | "et" | "y" | "e" | "en" | "och" | "og" | "plus" | "or" | "oder" | "ou" | "o" | "of" | "eller" | "\u{438}\u{43b}\u{438}" | "\u{438}"));
    let quote = |c: char| matches!(c, '"' | '\u{201c}' | '\u{201d}' | '\u{201e}' | '\u{ab}' | '\u{bb}');
    let single = single_quotes(all);
    // which stand in which can't be told
    if single.is_some() && all.contains(quote) {
        return false;
    }
    let all = single.as_deref().unwrap_or(all);
    // every second part stands between two quotes; one alone quotes nothing
    let v: Vec<&str> = all.split(quote).collect();
    let paired = v.len() % 2 == 1;
    // "Ann" is not all of "Ann Smith": another name right beside it belongs to it
    let open = |s: &str| {
        let w: Vec<&str> = s.split_whitespace().collect();
        let name = |i: Option<usize>| i.and_then(|i| w.get(i)).and_then(|w| w.chars().find(|c| c.is_alphanumeric())).is_some_and(|c| c.is_uppercase() || c.is_ascii_digit());
        let ends = |s: &str| s.ends_with(['.', ',', ':', ';', '?', '!', ')']);
        (0..w.len()).any(|a| {
            (a + 1..=w.len().min(a + part.len() + 2)).any(|b| {
                let v = words(&w[a..b].join(" "));
                // one that begins a sentence has a capital anyway
                let first = a < 2 || ends(w[a - 2]);
                let before = a > 0 && (joins(Some(w[a - 1])) || a > 1 && w[a - 1].ends_with(',') || !ends(w[a - 1]) && !first && name(Some(a - 1)));
                // "garden club list" is something else than "garden club"
                let goes_on = |w: &str| matches!(&*w.to_lowercase(), "from" | "in" | "on" | "at" | "to" | "for" | "of" | "with" | "this" | "is" | "will" | "forever" | "permanently" | "now" | "l\u{f6}schen" | "wirklich" | "aus" | "von" | "vom");
                let after = w[b - 1].ends_with(',') || !ends(w[b - 1]) && w.get(b).is_some_and(|n| joins(Some(n)) || n.chars().any(char::is_alphanumeric) && !goes_on(n));
                // a path ends with it
                (v == part || v.len() > part.len() && b == a + 1 && w[a].contains('/') && v.ends_with(&part)) && !before && !after
            })
        })
    };
    let alone = |i: usize| !joins(v[i - 1].split_whitespace().next_back()) && !joins(v.get(i + 1).and_then(|s| s.split_whitespace().next()));
    let quoted = paired && (1..v.len()).step_by(2).any(|i| words(v[i]) == part && alone(i));
    // where the reader has lost one of two, what stands in quotes can't be told
    !part.is_empty() && (quoted || paired && v.iter().step_by(2).any(|s| open(s)))
}

/// With `"` for each pair of single quotes around words, and None without one. "Ann's" has none.
fn single_quotes(s: &str) -> Option<String> {
    let mut c: Vec<char> = s.chars().map(|c| if matches!(c, '\u{2018}' | '\u{2019}') { '\'' } else { c }).collect();
    let word = |c: Option<&char>| c.is_some_and(|c| c.is_alphanumeric());
    let (mut open, mut any) = (None, false);
    for i in 0..c.len() {
        if c[i] != '\'' {
            continue;
        }
        let (before, after) = (word(i.checked_sub(1).and_then(|k| c.get(k))), word(c.get(i + 1)));
        match open {
            None if !before && c.get(i + 1).is_some_and(|c| !c.is_whitespace()) => open = Some(i),
            Some(o) if !after => {
                (c[o], c[i], open, any) = ('"', '"', None, true);
            }
            _ => {}
        }
    }
    any.then(|| c.into_iter().collect())
}

/// A digit of another script, which nothing here can add up. Raised ones and fractions are none.
fn foreign_digit(c: char) -> bool {
    c.is_numeric() && !c.is_ascii_digit() && !matches!(c, '\u{b2}' | '\u{b3}' | '\u{b9}' | '\u{bc}'..='\u{be}' | '\u{2070}'..='\u{218f}' | '\u{2460}'..='\u{24ff}')
}

/// A line with a number that may be a price in a currency nobody told us, or whose sign the reader missed or took for a letter. Only
/// a time, a date and a small number of something known are none.
fn may_cost(line: &str) -> bool {
    const PRICE: &[&str] = &[
        "total", "subtotal", "price", "sum", "per", "night", "cost", "costs", "fee", "fees", "amount", "due", "pay", "charge", "rate", "deposit", "from", "preis", "summe", "gesamt", "betrag", "nacht", "pro", "ab", "prix", "nuit", "precio", "noche",
        "prezzo", "totale", "notte", "importe", "montant", "tarif",
    ];
    const AFTER: &[&str] = &[
        "uhr", "st", "nd", "rd", "th", "min", "mins", "minutes", "h", "hrs", "hours", "days", "nights", "people", "persons", "person", "guest", "guests", "adult", "adults", "child", "children", "seats", "tickets", "tables", "rooms", "item", "items", "artikel",
        "personen", "g\u{e4}ste", "n\u{e4}chte", "tage", "stunden", "minuten", "personnes", "personas",
    ];
    const BEFORE: &[&str] = &["guests", "people", "persons", "adults", "children", "seats", "personen", "g\u{e4}ste", "erwachsene", "kinder"];
    const MONTHS: &[&str] = &[
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "sept", "oct", "nov", "dec", "january", "february", "march", "april", "june", "july", "august", "september", "october", "november", "december", "januar", "februar", "m\u{e4}rz", "mai",
        "juni", "juli", "oktober", "dezember", "okt", "dez", "janvier", "avril", "juin", "juillet",
    ];
    if line.chars().any(foreign_digit) {
        return true;
    }
    let low = line.to_lowercase();
    let w: Vec<&str> = low.split_whitespace().map(|w| w.trim_matches(|c: char| !c.is_alphanumeric())).collect();
    let is = |i: Option<usize>, list: &[&str]| i.and_then(|i| w.get(i)).is_some_and(|w| list.contains(w));
    let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    let harmless = |i: usize| {
        let n = w[i];
        let bare = n.strip_suffix("am").or_else(|| n.strip_suffix("pm")).unwrap_or(n);
        let clock: Vec<&str> = bare.split(':').collect();
        // "19:30"
        if clock.len() > 1 {
            return clock.len() < 4 && digits(clock[0]) && clock[0].parse::<u32>().is_ok_and(|h| h <= 24) && clock[1..].iter().all(|p| p.len() == 2 && digits(p) && *p < "60");
        }
        // "30.12.2026"
        let date: Vec<&str> = n.split(['/', '-', '.']).collect();
        if date.len() == 3 {
            return date.iter().all(|p| digits(p) && matches!(p.len(), 1 | 2 | 4)) && date.iter().filter(|p| p.len() == 4).count() <= 1;
        }
        let noon = |s: &str| matches!(s, "am" | "pm");
        // a time, and not the rent of a month
        if bare.len() < n.len() || digits(n) && w.get(i + 1).is_some_and(|w| noon(w)) {
            return digits(bare) && bare.parse::<u32>().is_ok_and(|h| (1..=12).contains(&h));
        }
        let end = n.find(|c: char| !c.is_ascii_digit()).unwrap_or(n.len());
        // "8pm", "2nd"
        if end < n.len() {
            return (1..=2).contains(&end) && AFTER.contains(&&n[end..]);
        }
        if n.len() == 4 {
            return (n.starts_with("202") || n.starts_with("203")) && w.iter().any(|w| MONTHS.contains(w));
        }
        let for_so_many = i > 1 && w[i - 1] == "for" && matches!(w[i - 2], "table" | "dinner" | "lunch") || i > 1 && w[i - 1] == "of" && matches!(w[i - 2], "party" | "group");
        n.len() <= 2 && (is(Some(i + 1), AFTER) || is(Some(i + 1), MONTHS) || is(i.checked_sub(1), MONTHS) || is(i.checked_sub(1), BEFORE) || for_so_many)
    };
    let numbers: Vec<usize> = (0..w.len()).filter(|&i| w[i].contains(|c: char| c.is_ascii_digit())).collect();
    !numbers.is_empty() && (w.iter().any(|w| PRICE.contains(w)) || !numbers.into_iter().all(harmless))
}

/// The currency at this end of a word that touches a number: a sign may stand against other letters, a code may not.
fn sign_at(word: &str, end: bool) -> Option<&'static str> {
    let one = if end { word.chars().next_back() } else { word.chars().next() }?;
    signs(word).or_else(|| signs(&one.to_string()).filter(|_| !one.is_alphabetic()))
}

/// Every amount with its currency, in hundredths. A number with two places and no currency beside it has "". None: there is one
/// that can't be read for sure.
pub(crate) fn amounts(s: &str) -> Option<Vec<(&'static str, u64)>> {
    amounts_and_rest(s).map(|r| r.0)
}

/// Also what is left of `s` without the numbers of these amounts.
#[allow(clippy::type_complexity)]
fn amounts_and_rest(s: &str) -> Option<(Vec<(&'static str, u64)>, String)> {
    let c: Vec<char> = s.to_lowercase().chars().collect();
    let mut rest = c.clone();
    let mut v = Vec::new();
    let mut i = 0;
    while i < c.len() {
        if !c[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        let blank = |k: Option<&char>| k.is_some_and(|k| matches!(k, ' ' | '\u{a0}' | '\u{2009}' | '\u{202f}'));
        let digits = |at: usize| c[at.min(c.len())..].iter().take_while(|k| k.is_ascii_digit()).count();
        loop {
            while i < c.len() && (c[i].is_ascii_digit() || matches!(c[i], '.' | ',' | '\'') && c.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
                i += 1;
            }
            // "1 234,50": one number, as long as there are only groups of three
            let so_far = &c[start..i];
            let first = so_far.iter().take_while(|k| k.is_ascii_digit()).count();
            if first <= 3 && so_far.iter().all(|k| k.is_ascii_digit() || blank(Some(k))) && blank(c.get(i)) && digits(i + 1) == 3 {
                i += 4;
                continue;
            }
            break;
        }
        // a number right beside it, with nothing but a blank between: whether they are one can't be told
        let beside = blank(c.get(i)) && digits(i + 1) > 0 || start > 1 && blank(c.get(start - 1)) && c[start - 2].is_ascii_digit();
        let word = |v: Vec<char>| v.into_iter().collect::<String>();
        let near = |k: &char| !k.is_whitespace() && !k.is_ascii_digit() && !matches!(k, '.' | ',' | ':' | '(' | ')' | '/');
        // a sign in the next line is this number's only if it stands there alone
        let word_at = |v: &mut dyn Iterator<Item = char>| {
            let v: Vec<char> = v.collect();
            let gap = v.iter().take_while(|k| k.is_whitespace()).count();
            let one: Vec<char> = v[gap..].iter().copied().take_while(near).collect();
            let next = v[gap + one.len()..].iter().find(|k| !blank(Some(k)));
            if v[..gap].contains(&'\n') && next.is_some_and(|k| k.is_ascii_digit()) { Vec::new() } else { one }
        };
        let mut before = word_at(&mut c[..start].iter().rev().copied());
        before.reverse();
        let after = word_at(&mut c[i..].iter().copied());
        let n: String = c[start..i].iter().filter(|k| !k.is_whitespace()).collect();
        let (left, right) = (word(before), word(after));
        // money, in a currency that can't be compared with what was agreed
        let strange = |w: &str, end: bool| if end { w.chars().next_back() } else { w.chars().next() }.is_some_and(|c| is_sign(c) && signs(&c.to_string()).is_none());
        // "A$" and "MX$" are other dollars than "$"
        let other = left.strip_suffix('$').is_some_and(|w| w.chars().count() <= 3 && !w.is_empty() && w.chars().all(char::is_alphabetic)) && signs(&left).is_none();
        if strange(&left, true) || strange(&right, false) || other {
            return None;
        }
        let places = n.rfind(['.', ',']).is_some_and(|k| n.len() - k == 3);
        // "$40 CAD"
        let code = signs(&right).filter(|_| left.ends_with('$') && right.chars().all(char::is_alphabetic));
        let Some(sign) = code.or_else(|| sign_at(&left, true)).or_else(|| sign_at(&right, false)).or(places.then_some("")) else { continue };
        if beside {
            return None;
        }
        // the last mark is the decimal one if two digits follow, and in front of three it only groups
        let (whole, cents) = match n.rfind(['.', ',']) {
            Some(k) if n.len() - k == 3 => (&n[..k], n[k + 1..].parse().ok()?),
            Some(k) if n.len() - k == 4 => (&n[..], 0),
            Some(_) => return None,
            None => (&n[..], 0),
        };
        let whole: u64 = whole.chars().filter(char::is_ascii_digit).collect::<String>().parse().ok()?;
        v.push((sign, whole.checked_mul(100)?.checked_add(cents)?));
        rest[start..i].fill(' ');
    }
    Some((v, rest.into_iter().collect()))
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
            Act::Delete | Act::Allow if self.text.is_none() && self.app.is_some() => Err("for `delete` and `allow` in an app, `text` names exactly what"),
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
            // nothing may stand beside what was agreed, and what can't be read as a whole may have something beside it
            Act::Send => {
                let out = d.near.as_ref().and_then(|n| n.out.as_deref()).map(exact);
                out.is_some_and(|o| self.text.as_deref().is_none_or(|t| o == exact(t)))
            }
            Act::Call => true,
            Act::Buy | Act::Book => {
                if page.chars().any(foreign_digit) {
                    return None;
                }
                let agreed = self.text.as_deref().map_or(Some(Vec::new()), amounts)?;
                let (shown, rest) = amounts_and_rest(page)?;
                // paying without seeing how much is another matter
                // and no number may be left that could be a price, beside those that are read for sure
                let seen = (d.act == Act::Book || !shown.is_empty()) && !rest.lines().any(may_cost);
                seen && shown.iter().all(|(sign, n)| agreed.iter().any(|(s, most)| (s == sign || sign.is_empty()) && n <= most))
            }
            // the thing itself has to be named: a bare "Delete" on another page is another one
            Act::Delete | Act::Allow => match (self.text.as_deref(), &d.thing) {
                // a row by all of its words: its page can name anything
                (t, Some(Thing::Row(r))) => t.is_some_and(|t| exact(&r.to_lowercase()) == exact(&t.to_lowercase())),
                // the title of the page is no name of what is deleted there
                (None, _) => d.near.is_none(),
                (Some(t), _) if fold(t).chars().count() < 3 => false,
                (Some(t), Some(Thing::Asked(s))) => has_words(s, t),
                (Some(t), None) => d.near.is_none() && has_words(&format!("{} {}", d.what, d.text.as_deref().unwrap_or_default()), t),
            },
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
            let mut whom = if whom.is_empty() { vec![0] } else { whom };
            // "Ann, Ann" is one Ann
            whom.sort_unstable();
            whom.dedup();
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
        Deed { to: Some(to.into()), text: Some(text.into()), near: Some(Near { apps: vec![app.into()], page: text.into(), out: Some(text.into()) }), ..Deed::new(Act::Send, "Tap 'Send'") }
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
    fn only_all_of_what_goes_out_counts() {
        let fits = |out: Option<&str>, agreed: Option<&str>| {
            let mut d = send("Ann", "Dinner at 8?", "Messages");
            d.near.as_mut().unwrap().out = out.map(Into::into);
            task(wish(Act::Send, &["Ann"], agreed, 1)).takes(&d)
        };
        let t = Some("Dinner at 8?");
        assert!(fits(t, t) && fits(Some("Dinner\nat 8?"), t) && fits(Some("anything"), None));
        // an old draft before it, on the page as well, and a field of which only a part shows
        assert!(!fits(Some("I quit. Dinner at 8?"), t) && !fits(Some("Dinner at B?"), t) && !fits(None, t) && !fits(None, None));
    }

    #[test]
    fn money_only_up_to_what_was_named() {
        let buy = |page: &str| Deed { to: Some("Basket".into()), near: Some(Near { apps: vec!["Messages".into()], page: page.into(), out: None }), ..Deed::new(Act::Buy, "Tap 'Pay'") };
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
    fn the_same_name_twice_uses_one_up() {
        let mut t = task(wish(Act::Send, &["Ann"], Some("hi"), 1));
        assert!(t.takes(&send("Ann, Ann", "hi", "Messages")));
        for _ in 0..3 {
            assert!(!t.takes(&send("Ann, Ann", "hi", "Messages")) && !t.takes(&send("Ann", "hi", "Messages")));
        }
    }

    #[test]
    fn a_yes_names_whole_words_and_money_of_any_kind_is_money() {
        let allow = |what: &str| task(wish(Act::Allow, &[], Some("1.JPG"), 1)).takes(&Deed { thing: Some(Thing::Asked(what.into())), near: Some(Near { apps: vec!["Messages".into()], ..Near::default() }), ..Deed::new(Act::Allow, what) });
        assert!(allow("Open /DCIM/1.JPG") && !allow("Open /DCIM/11.JPG") && !allow("Open /DCIM/1.JPGX"));
        for page in ["Total \u{20aa}900", "900 \u{20ba}", "\u{e3f}900", "900 \u{20b4}", "\u{20a6}900", "900\u{20ab}", "900 k\u{10d}"] {
            let book = Deed { near: Some(Near { apps: vec!["Messages".into()], page: page.into(), ..Near::default() }), ..Deed::new(Act::Book, "Tap 'Book'") };
            assert!(has_money(page) && !task(wish(Act::Book, &[], None, 1)).takes(&book), "{page} counted as nothing");
        }
        assert_eq!(amounts("\u{20aa}900 and 30 TL"), Some(vec![("ils", 90000), ("try", 3000)]));
    }

    #[test]
    fn amounts_are_read_whole_or_not_at_all() {
        for (s, n) in [("1 234,50 \u{20ac}", 123450), ("\u{20ac}1 234", 123400), ("Total \u{20ac}\n1\u{202f}234\n3 items", 123400), ("12 345 678 \u{20ac}", 1234567800), ("40 \u{20ac}\n300 g", 4000), ("900 euros", 90000)] {
            assert_eq!(amounts(s), Some(vec![("eur", n)]), "{s}");
        }
        assert_eq!(amounts("900 \u{440}\u{443}\u{431}."), Some(vec![("rub", 90000)]));
        assert_eq!(amounts("$40 CAD"), Some(vec![("cad", 4000)]));
        assert_eq!(amounts("HK$ 40"), Some(vec![("hkd", 4000)]));
        // cents set apart, two numbers in a row, somebody else's dollars
        for s in ["300 05 \u{20ac}", "\u{20ac}12 90", "MX$40"] {
            assert_eq!(amounts(s), None, "{s}");
        }
        let buy = |page: &str| {
            let d = Deed { near: Some(Near { apps: vec!["Messages".into()], page: page.into(), out: None }), ..Deed::new(Act::Buy, "Tap 'Pay'") };
            task(wish(Act::Buy, &[], Some("300 \u{20ac}"), 1)).takes(&d)
        };
        assert!(buy("Total 299,50 \u{20ac}") && !buy("Total 1 234,50 \u{20ac}") && !buy("Total \u{20ac}1 234"));
        let free = |page: &str| {
            let d = Deed { near: Some(Near { apps: vec!["Messages".into()], page: page.into(), out: None }), ..Deed::new(Act::Book, "Tap 'Book'") };
            task(wish(Act::Book, &[], None, 1)).takes(&d)
        };
        for page in ["Friday 19:30, 4 people", "30.12.2026 at 8 pm", "2026-12-30\nTable for 12", "Dec 30, 2026"] {
            assert!(free(page), "{page}");
        }
        for page in ["900 \u{440}\u{443}\u{431}.", "Total 900", "25 Xy", "1.234 a night", "Total 12,50"] {
            assert!(!free(page), "{page}");
        }
    }

    #[test]
    fn a_file_is_named_whole() {
        for (all, is) in [("Open 1.JPG", true), ("Delete \"1.JPG\"?", true), ("Open /DCIM/1.JPG", true), ("Delete IMG_1.JPG?", false), ("Delete a-1.JPG", false), ("Delete \"Garden 1.JPG\"?", false), ("Delete 1.JPG.zip", false)] {
            assert_eq!(has_words(all, "1.JPG"), is, "{all}");
        }
        assert!(!has_words("Swipe 'Garden 1.JPG' away", "1.JPG") && !has_words("Swipe the row 'Ann Smith' to its end", "Ann") && has_words("Ann's photo 1.JPG", "1.JPG"));
        assert!(has_words("Delete 'Garden club'", "garden club") && !has_words("IMG_1.JPG", "IMG"));
    }

    /// 155: a page has many rows.
    #[test]
    fn a_yes_for_one_row_covers_no_other_one() {
        let row = |t: &str| Deed { to: Some("List".into()), text: Some("List / Milk / Bread / Milk and eggs".into()), thing: Some(Thing::Row(t.into())), near: Some(Near { apps: vec!["Messages".into()], ..Near::default() }), ..Deed::new(Act::Delete, format!("Swipe the row '{t}' to its end")) };
        let fits = |t: &str| task(wish(Act::Delete, &[], Some("Milk"), 1)).takes(&row(t));
        assert!(fits("Milk") && !fits("Bread") && !fits("Milk and eggs") && !fits("Milk 2"));
        // who names the page names no row, and a button says nothing of what it deletes
        assert!(!Task::new(1, "u", 0, vec![wish(Act::Delete, &["List"], None, 1)]).takes(&row("Milk")));
        assert!(!task(wish(Act::Delete, &[], Some("Milk"), 1)).takes(&Deed { thing: None, ..row("Milk") }));
    }

    /// 170: what is deleted has a name of its own, whatever its page is called.
    #[test]
    fn the_title_of_a_page_names_nothing_that_is_deleted() {
        assert!(wish(Act::Delete, &["Notes"], None, 5).check().is_err() && wish(Act::Allow, &["Notes"], None, 1).check().is_err());
        for thing in [None, Some(Thing::Asked("Delete \"Milk\"?".into())), Some(Thing::Row("Milk".into()))] {
            let d = Deed { to: Some("Notes".into()), thing, near: Some(Near { apps: vec!["Messages".into()], ..Near::default() }), ..Deed::new(Act::Delete, "Tap 'Delete'") };
            assert!(!Task::new(1, "u", 0, vec![wish(Act::Delete, &["Notes"], None, 5)]).takes(&d), "{d:?}");
            let named = |who: &str| Task::new(1, "u", 0, vec![wish(Act::Delete, &[who], Some("Milk"), 5)]).takes(&d);
            assert!(named("Notes") == d.thing.is_some() && !named("Lists"), "{d:?}");
        }
    }

    /// 171: an amount that is read for sure doesn't speak for the number beside it.
    #[test]
    fn a_second_number_can_be_the_price() {
        for act in [Act::Buy, Act::Book] {
            let fits = |page: &str| {
                let d = Deed { near: Some(Near { apps: vec!["Messages".into()], page: page.into(), out: None }), ..Deed::new(act, "Tap it") };
                task(wish(act, &[], Some("5 \u{20ac}"), 1)).takes(&d)
            };
            assert!(fits("Fee 5 \u{20ac}") && fits("Fee 5 \u{20ac}\nFriday 19:30, 4 people") && fits("3 items\nTotal \u{20ac}5.00"));
            for page in ["Fee 5 \u{20ac}\nTotal E900", "Fee 5 \u{20ac}\nTotal 900", "Fee 5 \u{20ac} Total E900", "Fee 5 \u{20ac}, rent 900"] {
                assert!(!fits(page), "{act:?} {page}");
            }
        }
    }

    /// 172
    #[test]
    fn a_name_beside_a_name_and_a_lost_quote_name_nothing() {
        for (all, part, is) in [("Delete Ann Smith?", "Ann", false), ("Delete Ann Smith?", "Smith", false), ("Delete Ann Smith?", "Ann Smith", true), ("Delete Ann?", "Ann", true), ("Really? Delete Ann from this list?", "Ann", true), ("Delete \"Garden 1.JPG?", "1.JPG", false), ("Delete Ann and Bob?", "Ann", false), ("Delete Ann and Bob?", "Bob", false), ("Delete Ann, Bob?", "Ann", false), ("Delete Bob or Ann?", "Ann", false), ("Delete the list of Ann?", "Ann", true), ("Verwijder Bob of Ann?", "Ann", false), ("Verwijder Ann of Bob?", "Ann", false), ("Delete \u{201c}Ann\u{201d} and \u{201c}Bob\u{201d}?", "Bob", false), ("Delete \u{201c}Ann\u{201d}, \u{201c}Bob\u{201d}?", "Ann", false), ("Delete garden club list?", "garden club", false), ("Delete garden club?", "garden club", true)] {
            assert_eq!(has_words(all, part), is, "{all}: {part}");
        }
        assert!(may_cost("90 pm") && may_cost("90pm") && !may_cost("8 pm") && !may_cost("12pm") && !may_cost("7:30pm"));
    }

    /// 158: a sign that was read as a letter, words that go with prices, other digits.
    #[test]
    fn a_price_that_cant_be_read_for_sure_is_asked_about() {
        let free = |page: &str, agreed: Option<&str>| {
            let d = Deed { near: Some(Near { apps: vec!["Messages".into()], page: page.into(), out: None }), ..Deed::new(Act::Book, "Tap 'Book'") };
            task(wish(Act::Book, &[], agreed, 1)).takes(&d)
        };
        for page in ["Friday 19:30, 4 people", "8pm", "Guests: 7", "Party of 4\n2 nights", "Held for 4:59"] {
            assert!(free(page, None), "{page}");
        }
        for page in ["E900", "C90", "E9", "Total 90", "90/night", "90 per night", "90", "90 Kronor", "90kc", "1.234.567", "90:00", "\u{669}\u{660}", "\u{96f}\u{966} \u{20ac}"] {
            assert!(!free(page, None), "{page}");
        }
        // one that is read for sure doesn't speak for the other
        assert!(free("Fee 5 \u{20ac}\n4 people", Some("5 \u{20ac}")) && !free("Fee 5 \u{20ac}\nE900", Some("5 \u{20ac}")));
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
