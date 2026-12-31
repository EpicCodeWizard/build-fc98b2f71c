use crate::{Planes, Rect};

mod crop;
mod reader;
mod rows;
mod windows;

pub use self::windows::{Tune, WindowsOcr};
pub use reader::Reader;

#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    pub bounds: Rect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextLine {
    pub text: String,
    pub bounds: Rect,
    /// 0 to 1. A guess from how the text looks when the engine gives none.
    pub confidence: f32,
    pub words: Vec<Word>,
}

pub trait Ocr: Send + Sync {
    /// Lines in reading order. `area` None reads the whole picture. Empty on an engine failure.
    fn read(&self, p: &Planes, area: Option<Rect>) -> Vec<TextLine>;
    /// The same, or None once `cancelled` returns true, or when the engine failed. An engine that can
    /// stop early should.
    fn read_unless(&self, p: &Planes, area: Option<Rect>, cancelled: &dyn Fn() -> bool) -> Option<Vec<TextLine>> {
        (!cancelled()).then(|| self.read(p, area))
    }
}

/// Splits a line where words are far apart: a row's label and its value are two things to tap.
fn split_row(words: Vec<Word>, out: &mut Vec<TextLine>) {
    let mut run: Vec<Word> = Vec::new();
    for w in words {
        if let Some(last) = run.last() {
            // words of Hebrew and Arabic may come from the right
            let gap = (w.bounds.x - last.bounds.right()).max(last.bounds.x - w.bounds.right());
            if gap > 1.3 * w.bounds.h.max(last.bounds.h) {
                out.push(line_of(std::mem::take(&mut run)));
            }
        }
        run.push(w);
    }
    if !run.is_empty() {
        out.push(line_of(run));
    }
}

fn line_of(words: Vec<Word>) -> TextLine {
    let mut text = String::new();
    let mut bounds = Rect::default();
    for w in &words {
        // Chinese and Japanese come one character a word, and are written without spaces
        let joined = |c: Option<char>| c.is_some_and(|c| matches!(c, '\u{3000}'..='\u{9fff}' | '\u{ff00}'..='\u{ffef}'));
        if !text.is_empty() && !(joined(text.chars().last()) && joined(w.text.chars().next())) {
            text.push(' ');
        }
        text.push_str(&w.text);
        bounds = bounds.union(&w.bounds);
    }
    let confidence = guess(&text);
    TextLine { text, bounds, confidence, words }
}

/// Icons read as text come out as a stray sign or letter.
fn guess(text: &str) -> f32 {
    let (all, sane) = text.chars().filter(|c| !c.is_whitespace()).fold((0, 0), |(a, s), c| (a + 1, s + c.is_alphanumeric() as u32));
    let share = sane as f32 / all.max(1) as f32;
    0.35 + 0.4 * share + 0.2 * (all.min(3) as f32 / 3.0)
}
