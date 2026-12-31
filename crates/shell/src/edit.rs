//! The line being typed: what each key does to it, and what it looks like. No console here, so all of it can be tested.

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::complete::{Known, Proposal, hint, proposals};
use crate::words;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    /// `more`: something follows at once, so this was pasted and nobody pressed Enter.
    Enter { more: bool },
    Tab,
    BackTab,
    Left,
    Right,
    WordLeft,
    WordRight,
    Home,
    End,
    Up,
    Down,
    Backspace,
    Delete,
    /// The word before the cursor.
    CutWord,
    /// All before the cursor.
    CutStart,
    /// All behind it.
    CutEnd,
    Escape,
    Stop,
    Leave,
    Clear,
    Resized,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Did {
    Nothing,
    Changed,
    Run(String),
    /// Ctrl+C: the line is dropped.
    Dropped,
    Leave,
    Clear,
}

#[derive(Default)]
pub struct Editor {
    pub text: String,
    /// In bytes.
    pub cursor: usize,
    /// What was run, the newest last. Only for this session; the file is another matter.
    pub history: Vec<String>,
    /// While going through it: where, and what was typed before.
    back: Option<(usize, String)>,
    /// While Tab goes through the proposals: the line before, all of them, and which one.
    tabbed: Option<(String, usize, Vec<Proposal>, usize)>,
    pub list: Vec<Proposal>,
}

pub fn width(s: &str) -> usize {
    s.width()
}

/// What a console shows of it: without the codes for colours.
fn seen(s: &str) -> usize {
    let mut parts = s.split('\x1b');
    let first = parts.next().map_or(0, width);
    first + parts.map(|p| width(p.split_once('m').map_or(p, |x| x.1))).sum::<usize>()
}

/// Breaks long lines between words, and goes on under the first letter. A console breaks them anywhere.
pub fn wrap(s: &str, columns: usize) -> String {
    let mut out: Vec<String> = Vec::new();
    for line in s.split('\n') {
        if seen(line) <= columns {
            out.push(line.into());
            continue;
        }
        let lead = " ".repeat((line.len() - line.trim_start_matches(' ').len()).min(columns / 2));
        let mut now = lead.clone();
        for w in line.trim_start_matches(' ').split(' ') {
            if seen(&now) + 1 + seen(w) > columns && seen(&now) > lead.len() {
                out.push(std::mem::replace(&mut now, lead.clone()));
            }
            if now.len() > lead.len() {
                now.push(' ');
            }
            now += w;
        }
        out.push(now);
    }
    out.join("\n")
}

/// Cut to so many columns.
pub fn fit(s: &str, most: usize) -> String {
    if width(s) <= most {
        return s.into();
    }
    let mut out = String::new();
    let mut w = 0;
    for g in s.graphemes(true) {
        w += width(g);
        if w >= most {
            break;
        }
        out += g;
    }
    out + "…"
}

impl Editor {
    pub fn new(history: Vec<String>) -> Editor {
        Editor { history, ..Editor::default() }
    }

    fn before(&self) -> usize {
        self.text[..self.cursor].graphemes(true).next_back().map_or(0, str::len)
    }

    fn after(&self) -> usize {
        self.text[self.cursor..].graphemes(true).next().map_or(0, str::len)
    }

    fn word_left(&self) -> usize {
        let t = self.text[..self.cursor].trim_end();
        t.rfind(|c: char| c.is_whitespace() || c == ';').map_or(0, |i| i + 1)
    }

    fn word_right(&self) -> usize {
        let t = &self.text[self.cursor..];
        let lead = t.len() - t.trim_start().len();
        self.cursor + t[lead..].find(char::is_whitespace).map_or(t.len(), |i| lead + i)
    }

    fn insert(&mut self, s: &str) {
        self.text.insert_str(self.cursor, s);
        self.cursor += s.len();
    }

    fn set(&mut self, t: String) {
        self.cursor = t.len();
        self.text = t;
    }

    /// Older or newer lines that begin with what was typed.
    fn walk(&mut self, up: bool) -> bool {
        let (at, typed) = self.back.clone().unwrap_or_else(|| (self.history.len(), self.text.clone()));
        let good = |i: &usize| self.history[*i].starts_with(&typed) && self.history[*i] != self.text;
        let next = if up { (0..at).rev().find(good) } else { (at + 1..self.history.len()).find(good) };
        match next {
            Some(i) => {
                self.set(self.history[i].clone());
                self.back = Some((i, typed));
            }
            None if !up && self.back.is_some() => {
                self.set(typed);
                self.back = None;
            }
            None => return false,
        }
        true
    }

    fn tab(&mut self, known: &Known, forward: bool) -> bool {
        if self.tabbed.is_none() {
            let v = proposals(&self.text[..self.cursor], known);
            if v.is_empty() {
                return false;
            }
            let last = v.len() - 1;
            self.tabbed = Some((self.text.clone(), self.cursor, v, if forward { 0 } else { last }));
        } else if let Some((_, _, v, i)) = &mut self.tabbed {
            *i = if forward { (*i + 1) % v.len() } else { (*i + v.len() - 1) % v.len() };
        }
        if let Some((line, cursor, v, i)) = &self.tabbed {
            let p = &v[*i];
            let rest = &line[*cursor..];
            // no second space, and none is lost
            let t = if rest.starts_with(' ') { p.text.trim_end() } else { &p.text };
            self.text = format!("{}{t}{rest}", &line[..p.at.start]);
            self.cursor = p.at.start + t.len();
        }
        // the only one: Tab again goes on from here
        if self.tabbed.as_ref().is_some_and(|t| t.2.len() == 1) {
            self.tabbed = None;
        }
        true
    }

    pub fn press(&mut self, k: Key, known: &Known) -> Did {
        if !matches!(k, Key::Tab | Key::BackTab | Key::Resized) {
            self.tabbed = None;
        }
        if !matches!(k, Key::Up | Key::Down | Key::Resized) {
            self.back = None;
        }
        let end = self.cursor == self.text.len();
        match k {
            Key::Char(c) if !c.is_control() => self.insert(c.encode_utf8(&mut [0; 4])),
            Key::Char(_) => return Did::Nothing,
            // several lines at once wait for a real Enter
            Key::Enter { more: true } => {
                if !self.text.is_empty() && !self.text[..self.cursor].trim_end().ends_with(';') {
                    self.insert("; ");
                }
            }
            Key::Enter { more: false } => {
                let line = std::mem::take(&mut self.text);
                self.cursor = 0;
                self.list.clear();
                let line = line.trim().trim_end_matches(';').trim_end().to_string();
                return Did::Run(line);
            }
            Key::Tab | Key::BackTab => {
                if !self.tab(known, k == Key::Tab) {
                    return Did::Nothing;
                }
                // the list stays as it was, with the chosen one marked
                if let Some(t) = &self.tabbed {
                    self.list = t.2.clone();
                    return Did::Changed;
                }
            }
            Key::Left => self.cursor -= self.before(),
            Key::Right | Key::End if end => {
                let h = hint(&self.text, known);
                // the usage is no text to take over
                if h.is_empty() || h.starts_with(['<', '[']) {
                    return Did::Nothing;
                }
                self.insert(&h);
            }
            Key::Right => self.cursor += self.after(),
            Key::WordLeft => self.cursor = self.word_left(),
            Key::WordRight => self.cursor = self.word_right(),
            Key::Home => self.cursor = 0,
            Key::End => self.cursor = self.text.len(),
            Key::Up | Key::Down => {
                if !self.walk(k == Key::Up) {
                    return Did::Nothing;
                }
                self.list.clear();
                return Did::Changed;
            }
            Key::Backspace => {
                let n = self.before();
                self.text.replace_range(self.cursor - n..self.cursor, "");
                self.cursor -= n;
            }
            Key::Delete => {
                let n = self.after();
                self.text.replace_range(self.cursor..self.cursor + n, "");
            }
            Key::CutWord => {
                let from = self.word_left();
                self.text.replace_range(from..self.cursor, "");
                self.cursor = from;
            }
            Key::CutStart => {
                self.text.replace_range(..self.cursor, "");
                self.cursor = 0;
            }
            Key::CutEnd => self.text.truncate(self.cursor),
            Key::Escape => {
                self.text.clear();
                self.cursor = 0;
            }
            Key::Stop => {
                self.text.clear();
                self.cursor = 0;
                self.list.clear();
                return Did::Dropped;
            }
            Key::Leave if self.text.is_empty() => return Did::Leave,
            Key::Leave => return Did::Nothing,
            Key::Clear => return Did::Clear,
            Key::Resized => return Did::Changed,
        }
        self.refresh(known);
        Did::Changed
    }

    /// The list under the line, after a key or when something new is known of the phone.
    pub fn refresh(&mut self, known: &Known) {
        if self.tabbed.is_none() {
            self.list = if self.text.trim().is_empty() { Vec::new() } else { proposals(&self.text[..self.cursor], known) };
        }
    }
}

/// How much of it is coloured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    pub colour: bool,
}

impl Look {
    pub fn paint(&self, code: &str, s: &str) -> String {
        if self.colour && !s.is_empty() { format!("\x1b[{code}m{s}\x1b[0m") } else { s.into() }
    }

    pub fn grey(&self, s: &str) -> String {
        self.paint("90", s)
    }

    pub fn good(&self, s: &str) -> String {
        self.paint("32", s)
    }

    pub fn bad(&self, s: &str) -> String {
        self.paint("31", s)
    }

    pub fn name(&self, s: &str) -> String {
        self.paint("36", s)
    }
}

pub struct Shown {
    pub row: String,
    /// Where the cursor stands in it.
    pub column: usize,
    pub below: Vec<String>,
}

impl Editor {
    /// One row, however long the line is: it moves sideways with the cursor. Nothing touches the last column, where some
    /// consoles wrap and others don't.
    pub fn show(&self, prompt: &str, columns: usize, rows: usize, look: Look, known: &Known) -> Shown {
        let room = columns.saturating_sub(width(prompt) + 2).max(8);
        let mut from = 0;
        for g in self.text[..self.cursor].graphemes(true) {
            if width(&self.text[from..self.cursor]) < room {
                break;
            }
            from += g.len();
        }
        let mut to = self.cursor;
        for g in self.text[self.cursor..].graphemes(true) {
            if width(&self.text[from..to + g.len()]) > room {
                break;
            }
            to += g.len();
        }
        let part = &self.text[from..to];
        let n = part.find(|c: char| !c.is_alphanumeric() && c != '_' && c != '-').unwrap_or(part.len());
        let text = if from == 0 && words::is_word(&part[..n]) { look.name(&part[..n]) + &part[n..] } else { part.into() };
        let end = self.cursor == self.text.len();
        let grey = if end { hint(&self.text, known) } else { String::new() };
        let left = room.saturating_sub(width(part));
        let mut below = Vec::new();
        // without colours nobody could tell it from what was typed
        let grey = if look.colour {
            look.grey(&fit(&grey, left))
        } else {
            if grey.starts_with(['<', '[']) {
                below.push(fit(&format!("  {grey}"), columns.saturating_sub(1)));
            }
            String::new()
        };
        let chosen = self.tabbed.as_ref().map(|t| t.3);
        let names = self.list.iter().map(|p| width(&p.shown)).max().unwrap_or(0).min(columns / 2);
        for (i, p) in self.list.iter().enumerate().take(rows.saturating_sub(3)) {
            let mark = if chosen == Some(i) { ">" } else { " " };
            let shown = fit(&p.shown, names.max(1));
            let gap = " ".repeat(names.saturating_sub(width(&shown)));
            let about = fit(&p.about, columns.saturating_sub(names + 6));
            let line = format!("{mark} {shown}{gap}  ");
            below.push(if chosen == Some(i) { look.paint("7", &line) + &look.grey(&about) } else { line + &look.grey(&about) });
        }
        Shown { row: format!("{}{text}{grey}", look.grey(prompt)), column: width(prompt) + width(&self.text[from..self.cursor]), below }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known() -> Known {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect();
        Known { apps: v(&["Notes", "Numbers", "Input Probe"]), labels: v(&["New Note"]), phones: Vec::new() }
    }

    fn typed(e: &mut Editor, s: &str) {
        for c in s.chars() {
            e.press(Key::Char(c), &known());
        }
    }

    const ENTER: Key = Key::Enter { more: false };
    const PLAIN: Look = Look { colour: false };

    #[test]
    fn long_lines_break_between_words() {
        let t = "  Not done: \x1b[31mSpotlight\x1b[0m is open and shows suggestions\nshort";
        let w = wrap(t, 24);
        assert!(w.lines().all(|l| seen(l) <= 24), "{w}");
        assert_eq!(w.split_whitespace().collect::<Vec<_>>(), t.split_whitespace().collect::<Vec<_>>());
        assert!(w.lines().take(3).all(|l| l.starts_with("  ")) && w.ends_with("\nshort"), "{w}");
        assert_eq!(wrap(&"x".repeat(50), 20), "x".repeat(50), "a path stays whole");
    }

    #[test]
    fn letters_of_several_parts_are_one() {
        let mut e = Editor::default();
        typed(&mut e, "tap é👨‍👩‍👧x");
        e.press(Key::Left, &known());
        e.press(Key::Backspace, &known());
        assert_eq!((&*e.text, e.cursor), ("tap éx", "tap é".len()));
        e.press(Key::Backspace, &known());
        e.press(Key::Delete, &known());
        assert_eq!(e.text, "tap ");
    }

    #[test]
    fn tab_goes_round_and_enter_runs_what_stands_there() {
        let mut e = Editor::default();
        typed(&mut e, "open n");
        assert_eq!(e.list.iter().map(|p| &*p.shown).collect::<Vec<_>>()[..2], ["Notes", "Numbers"]);
        e.press(Key::Tab, &known());
        assert_eq!(e.text, "open Notes ");
        e.press(Key::Tab, &known());
        assert_eq!(e.text, "open Numbers ");
        e.press(Key::BackTab, &known());
        assert_eq!(e.press(ENTER, &known()), Did::Run("open Notes".into()));
        assert!(e.text.is_empty() && e.list.is_empty());
        // Enter takes no proposal by itself
        typed(&mut e, "open n");
        assert_eq!(e.press(ENTER, &known()), Did::Run("open n".into()));
    }

    #[test]
    fn the_right_key_takes_the_hint() {
        let mut e = Editor::default();
        typed(&mut e, "open No");
        e.press(Key::Right, &known());
        assert_eq!(e.text, "open Notes");
        e.press(Key::Escape, &known());
        typed(&mut e, "tap ");
        // "<label or x y>" is no text
        assert_eq!(e.press(Key::Right, &known()), Did::Nothing);
    }

    #[test]
    fn history_begins_with_what_was_typed() {
        let mut e = Editor { history: ["home", "open Notes", "tap A", "open Clock"].map(String::from).to_vec(), ..Editor::default() };
        typed(&mut e, "op");
        for want in ["open Clock", "open Notes", "open Notes"] {
            e.press(Key::Up, &known());
            assert_eq!(e.text, want);
        }
        e.press(Key::Down, &known());
        e.press(Key::Down, &known());
        assert_eq!(e.text, "op");
    }

    #[test]
    fn a_paste_of_lines_waits_for_enter() {
        let mut e = Editor::default();
        typed(&mut e, "home");
        assert_eq!(e.press(Key::Enter { more: true }, &known()), Did::Changed);
        typed(&mut e, "back");
        assert_eq!(e.press(ENTER, &known()), Did::Run("home; back".into()));
    }

    #[test]
    fn ctrl_d_leaves_only_an_empty_line() {
        let mut e = Editor::default();
        typed(&mut e, "a");
        assert_eq!(e.press(Key::Leave, &known()), Did::Nothing);
        assert_eq!(e.press(Key::Stop, &known()), Did::Dropped);
        assert_eq!(e.press(Key::Leave, &known()), Did::Leave);
    }

    #[test]
    fn a_long_line_stays_in_one_row() {
        let mut e = Editor::default();
        typed(&mut e, &"type 漢字 and more ".repeat(20));
        for look in [PLAIN, Look { colour: true }] {
            let s = e.show("iphone> ", 40, 20, look, &known());
            assert!(s.column < 40 && s.column > 20, "{}", s.column);
        }
        assert!(width(&e.show("iphone> ", 40, 20, PLAIN, &known()).row) < 40);
        e.press(Key::Home, &known());
        let s = e.show("iphone> ", 40, 20, PLAIN, &known());
        assert!(s.column == 8 && width(&s.row) < 40 && s.row.starts_with("iphone> type"), "{}", s.row);
    }

    #[test]
    fn without_colour_nothing_that_wasnt_typed_stands_in_the_line() {
        let mut e = Editor::default();
        typed(&mut e, "open No");
        let s = e.show("> ", 60, 20, PLAIN, &known());
        assert_eq!(s.row, "> open No");
        assert!(s.below[0].contains("Notes") && !s.below[0].contains('\x1b'), "{:?}", s.below);
        let s = e.show("> ", 60, 20, Look { colour: true }, &known());
        assert!(s.row.contains("\x1b[90mtes\x1b[0m"), "{:?}", s.row);
    }
}
