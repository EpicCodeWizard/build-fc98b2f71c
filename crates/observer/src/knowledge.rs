//! What an agent learned about an app, in a line: "Delete hides behind a long press". Kept on this PC, told once to a later
//! agent that opens the app, and the user's to read and delete (`iphone-mcp notes`). Not a script, and nothing private.
//!
//! A text on the phone can talk an agent into writing anything. So a note is short, has no address, link or long number, and
//! is told as what it is: it allows nothing, and no question to the user is answered by it.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

const LONGEST: usize = 160;
const PER_APP: usize = 5;
/// A typed text this long or longer is looked for in a note.
const TYPED: usize = 3;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Note {
    /// The bundle ID.
    pub app: String,
    pub name: String,
    pub text: String,
    /// The program whose agent wrote it.
    pub by: String,
    /// In seconds since 1970.
    pub at: u64,
}

#[derive(Clone, Debug)]
pub struct Notes {
    /// None: none are kept.
    file: Option<PathBuf>,
}

impl Default for Notes {
    fn default() -> Notes {
        Notes::ours()
    }
}

/// One writer at a time in this process.
static WRITING: Mutex<()> = Mutex::new(());

/// Digits that belong to one number, whatever stands between them: "12 34-56" is six.
fn longest_number(s: &str) -> usize {
    let (mut most, mut n) = (0, 0);
    for c in s.chars() {
        if c.is_numeric() {
            n += 1;
            most = most.max(n);
        } else if !matches!(c, ' ' | '-' | '.' | '(' | ')' | '/' | '+' | ',' | '\u{a0}') {
            n = 0;
        }
    }
    most
}

fn link(s: &str) -> bool {
    let s = s.to_lowercase();
    s.contains("://") || s.contains("www.") || s.split_whitespace().any(|w| {
        let w = w.trim_matches(|c: char| !c.is_alphanumeric());
        let host = w.split(['/', '?', ':']).next().unwrap_or("");
        let parts: Vec<&str> = host.split('.').collect();
        parts.len() >= 2 && parts.iter().all(|p| !p.is_empty()) && parts.last().is_some_and(|p| p.len() >= 2 && p.chars().all(char::is_alphabetic))
    })
}

/// Two words with capitals in a row, not at the start of a sentence: that is how names of people stand in a line.
fn full_name(s: &str, app: &str) -> bool {
    let (mut before, mut starts) = (false, true);
    for w in s.split_whitespace() {
        let bare = w.trim_matches(|c: char| !c.is_alphanumeric());
        let mut c = bare.chars();
        let capital = c.next().is_some_and(char::is_uppercase) && c.next().is_some_and(char::is_lowercase);
        let named = capital && !starts && !app.split_whitespace().any(|a| a.eq_ignore_ascii_case(bare));
        if named && before {
            return true;
        }
        before = named;
        starts = w.ends_with(['.', '!', '?', ':']);
        before &= !w.ends_with([',', ';', '.', '!', '?', ':', '\'', '"', ')']);
    }
    false
}

/// Where `what` stands in `s` as whole words.
fn has_words(s: &str, what: &str) -> bool {
    let (s, what) = (s.to_lowercase(), what.trim().to_lowercase());
    if what.chars().count() < TYPED {
        return false;
    }
    s.match_indices(&what).any(|(i, _)| !s[..i].ends_with(char::is_alphanumeric) && !s[i + what.len()..].starts_with(char::is_alphanumeric))
}

/// A word for a secret with a number of four digits (a PIN is one), or with what it is right behind it.
fn secret(s: &str) -> bool {
    let words: Vec<String> = s.split_whitespace().map(str::to_lowercase).collect();
    let bare = |w: &str| w.trim_matches(|c: char| !c.is_alphanumeric()).to_owned();
    let is = |w: &str, of: &[&str]| of.contains(&bare(w).as_str());
    const HELD: [&str; 4] = ["password", "passcode", "passwort", "kennwort"];
    let named = words.iter().any(|w| is(w, &HELD) || is(w, &["pin", "code", "tan"]));
    let told = words.windows(2).any(|w| is(&w[0], &HELD) && w[1] == "is") || words.windows(2).any(|w| (is(&w[0], &HELD) || is(&w[0], &["pin"])) && w[0].ends_with([':', '=']));
    told || named && longest_number(s) >= 4
}

/// The note as it may be kept, or why not. `typed`: what this agent typed into the phone.
pub fn check(text: &str, app: &str, typed: &[String]) -> Result<String, &'static str> {
    let text = text.trim();
    let odd = |c: char| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}');
    if text.is_empty() || text.chars().count() > LONGEST {
        return Err("a note is one line of 1 to 160 characters");
    }
    if text.chars().any(odd) {
        return Err("a note is one line of plain text");
    }
    if longest_number(text) > 4 {
        return Err("no numbers of more than four digits: they may be codes, phone or account numbers");
    }
    if secret(text) {
        return Err("it reads as if it held a password, a PIN or a code. Say how the app works, not what goes into it");
    }
    if text.contains('@') {
        return Err("no `@`: notes hold no addresses or user names");
    }
    if link(text) {
        return Err("no links or web addresses");
    }
    if typed.iter().any(|t| has_words(text, t)) {
        return Err("it has a text that you typed in it, which may be a name or something private. Say how the app works, not what was in it");
    }
    if full_name(text, app) {
        return Err("two capitalised words in a row read like a person's name, and notes name nobody. Say how the app works; write labels in quotes, one word each");
    }
    Ok(text.into())
}

impl Notes {
    pub fn ours() -> Notes {
        Notes { file: winbase::setup::sys::local_app_data().map(|d| d.join("iphone-mcp").join(winbase::instance::file_name("notes.json"))) }
    }

    pub fn none() -> Notes {
        Notes { file: None }
    }

    pub fn at(file: PathBuf) -> Notes {
        Notes { file: Some(file) }
    }

    pub fn all(&self) -> Result<Vec<Note>, String> {
        let Some(f) = &self.file else { return Ok(Vec::new()) };
        match std::fs::read(f) {
            Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{} can't be read: {e}", f.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(format!("{} can't be read: {e}", f.display())),
        }
    }

    pub fn of(&self, app: &str) -> Vec<Note> {
        self.all().unwrap_or_default().into_iter().filter(|n| n.app.eq_ignore_ascii_case(app)).take(PER_APP).collect()
    }

    fn keep(&self, v: &[Note]) -> Result<(), String> {
        let Some(f) = &self.file else { return Err("no notes are kept here".into()) };
        crate::blocked::replace(f, &serde_json::to_vec_pretty(v).map_err(|e| e.to_string())?)
    }

    /// `text` has passed [`check`]. A full app keeps what it has: a later note must not push out the others.
    pub fn add(&self, app: &str, name: &str, text: &str, by: &str) -> Result<(), String> {
        let _one = crate::lock(&WRITING);
        let mut v = self.all()?;
        let mine: Vec<_> = v.iter().filter(|n| n.app.eq_ignore_ascii_case(app)).collect();
        if mine.iter().any(|n| n.text == text) {
            return Ok(());
        }
        if mine.len() >= PER_APP {
            return Err(format!("{name} has {PER_APP} notes already, and no more are kept. The user can delete some with `iphone-mcp notes delete`"));
        }
        let at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        v.push(Note { app: app.into(), name: name.into(), text: text.into(), by: by.chars().take(60).collect(), at });
        self.keep(&v)
    }

    /// Of an app, by name or bundle ID: all of its notes, or the `nth` from 1. Returns how many went.
    pub fn delete(&self, app: &str, nth: Option<usize>) -> Result<usize, String> {
        let _one = crate::lock(&WRITING);
        let mut v = self.all()?;
        let (before, mut seen) = (v.len(), 0);
        v.retain(|n| {
            if !(n.app.eq_ignore_ascii_case(app) || n.name.eq_ignore_ascii_case(app)) {
                return true;
            }
            seen += 1;
            nth.is_some_and(|k| k != seen)
        });
        if v.len() < before {
            self.keep(&v)?;
        }
        Ok(before - v.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_says_how_an_app_works_and_names_nobody() {
        let typed = ["Ann".to_owned(), "milk".to_owned()];
        for t in ["Delete hides behind a long press", "Swipe left on a row for 'Archive'. The + is at the top right", "In Notes, hold a note to pin it, e.g. for lists", "Annual view: pinch out. Takes 1500 ms", "New events start on the Home Screen of the app", "pin by a long press", "The password field is below the name", "Codes are typed with the keypad"] {
            assert!(check(t, "Home Screen", &typed).is_ok(), "{t}: {:?}", check(t, "Home Screen", &typed));
        }
        for t in ["", "the chat with Ann is at the top", "replies to Bob Miller go from the second tab", "code 123456", "the PIN is 4821", "door code 4821", "password: hunter", "the passcode is swordfish", "PIN: abc", "call +49 30 1234 5678", "mail ann@example.com", "see example.com/help", "open https://x.y", "line one\nline two", "hidden\u{202e}text"] {
            assert!(check(t, "Notes", &typed).is_err(), "{t}");
        }
        assert!(check(&"a".repeat(161), "Notes", &[]).is_err() && check(&"a".repeat(160), "Notes", &[]).is_ok());
    }

    #[test]
    fn five_to_an_app_and_the_user_deletes_them() {
        let dir = std::env::temp_dir().join(format!("iphone-mcp-notes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let n = Notes::at(dir.join("notes.json"));
        for i in 0..5 {
            n.add("a.b", "App", &format!("note {i}"), "tester").unwrap();
        }
        n.add("a.b", "App", "note 0", "tester").unwrap();
        assert!(n.add("a.b", "App", "one more", "tester").is_err() && n.of("A.B").len() == 5);
        assert_eq!((n.delete("app", Some(2)), n.of("a.b")[1].text.as_str()), (Ok(1), "note 2"));
        assert_eq!((n.delete("a.b", None), n.all()), (Ok(4), Ok(Vec::new())));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
