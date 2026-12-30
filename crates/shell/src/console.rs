//! The keys and rows of a Windows console.

use std::io::Write;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Console::*;
use windows::Win32::System::Threading::WaitForSingleObject;

use crate::edit::{Key, Shown};

fn std_handle(which: STD_HANDLE) -> Option<(HANDLE, CONSOLE_MODE)> {
    let mut m = CONSOLE_MODE::default();
    // SAFETY: our own standard handle, and a valid out pointer. A file or a pipe has no mode.
    unsafe {
        let h = GetStdHandle(which).ok()?;
        GetConsoleMode(h, &mut m).ok()?;
        Some((h, m))
    }
}

/// Somebody can read what we print and type an answer. Both have to be a console: whoever starts a program from another one
/// has pipes there.
pub fn is_real() -> bool {
    std_handle(STD_INPUT_HANDLE).is_some() && std_handle(STD_OUTPUT_HANDLE).is_some()
}

/// Makes Ctrl+C a signal and no key. A program that ran here before may have left it as a key.
pub fn hear_ctrl_c() {
    if let Some((h, m)) = std_handle(STD_INPUT_HANDLE) {
        // SAFETY: a console handle.
        let _ = unsafe { SetConsoleMode(h, m | ENABLE_PROCESSED_INPUT) };
    }
}

/// Colours and moving the cursor work on standard output.
pub fn understands_codes() -> bool {
    let Some((h, m)) = std_handle(STD_OUTPUT_HANDLE) else { return false };
    // SAFETY: a console handle.
    unsafe { SetConsoleMode(h, m | ENABLE_VIRTUAL_TERMINAL_PROCESSING | ENABLE_PROCESSED_OUTPUT).is_ok() }
}

/// Columns and rows of the window.
pub fn size() -> (usize, usize) {
    let Some((h, _)) = std_handle(STD_OUTPUT_HANDLE) else { return (100, 30) };
    let mut i = CONSOLE_SCREEN_BUFFER_INFO::default();
    // SAFETY: a console handle and a valid out pointer.
    if unsafe { GetConsoleScreenBufferInfo(h, &mut i) }.is_err() {
        return (100, 30);
    }
    let r = i.srWindow;
    ((r.Right - r.Left + 1).max(20) as usize, (r.Bottom - r.Top + 1).max(4) as usize)
}

/// Every key comes to us, Ctrl+C too, until this is dropped.
pub struct Raw {
    input: HANDLE,
    before: CONSOLE_MODE,
    /// The first half of an emoji.
    half: u16,
}

impl Drop for Raw {
    fn drop(&mut self) {
        // SAFETY: the handle we got in `new`.
        let _ = unsafe { SetConsoleMode(self.input, self.before) };
    }
}

impl Raw {
    pub fn new() -> Option<Raw> {
        let (input, before) = std_handle(STD_INPUT_HANDLE)?;
        // SAFETY: a console handle.
        unsafe { SetConsoleMode(input, ENABLE_WINDOW_INPUT | ENABLE_EXTENDED_FLAGS | (before & ENABLE_QUICK_EDIT_MODE)) }.ok()?;
        Some(Raw { input, before, half: 0 })
    }

    fn waiting(&self, ms: u32) -> bool {
        // SAFETY: a console handle, which is signalled while there is input.
        unsafe { WaitForSingleObject(self.input, ms) == WAIT_OBJECT_0 }
    }

    fn one(&mut self) -> Option<Key> {
        let mut r = [INPUT_RECORD::default()];
        let mut n = 0;
        // SAFETY: a console handle and a buffer of one record.
        unsafe { ReadConsoleInputW(self.input, &mut r, &mut n) }.ok()?;
        if n == 0 {
            return None;
        }
        match r[0].EventType as u32 {
            WINDOW_BUFFER_SIZE_EVENT => Some(Key::Resized),
            KEY_EVENT => {
                // SAFETY: the type says which part of the union is filled.
                let (k, c) = unsafe { (r[0].Event.KeyEvent, r[0].Event.KeyEvent.uChar.UnicodeChar) };
                self.key(k.bKeyDown.as_bool(), k.wVirtualKeyCode, c, k.dwControlKeyState)
            }
            _ => None,
        }
    }

    fn key(&mut self, down: bool, code: u16, c: u16, state: u32) -> Option<Key> {
        // Alt and digits end with the Alt key going up
        if !down && (code != 0x12 || c == 0) {
            return None;
        }
        if (0xd800..0xdc00).contains(&c) {
            self.half = c;
            return None;
        }
        if (0xdc00..0xe000).contains(&c) {
            return char::decode_utf16([std::mem::take(&mut self.half), c]).next()?.ok().map(Key::Char);
        }
        key_of(code, char::from_u32(c.into()).unwrap_or('\0'), state)
    }

    /// The next key, or None after `ms`.
    pub fn key_within(&mut self, ms: u32) -> Option<Key> {
        if !self.waiting(ms) {
            return None;
        }
        let k = self.one()?;
        if k != (Key::Enter { more: false }) {
            return Some(k);
        }
        // a hand is never this quick: letters right behind it mean a paste. They are only looked at: whatever else is there,
        // such as Ctrl+C or Ctrl+D, is still to be read when this line has run
        let end = Instant::now() + PASTE;
        loop {
            if let Some(more) = waiting_keys(self.input).first().map(|k| matches!(k, Key::Char(_) | Key::Enter { .. })) {
                return Some(Key::Enter { more });
            }
            if Instant::now() >= end {
                return Some(Key::Enter { more: false });
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

const PASTE: Duration = Duration::from_millis(3);

/// The keys that wait to be read, which stay there. Half an emoji counts as a letter.
fn waiting_keys(input: HANDLE) -> Vec<Key> {
    let mut r = vec![INPUT_RECORD::default(); 1024];
    let mut n = 0;
    // SAFETY: a console handle and a buffer of so many records.
    if unsafe { PeekConsoleInputW(input, &mut r, &mut n) }.is_err() {
        return Vec::new();
    }
    let keys = r.iter().take(n as usize).filter(|r| r.EventType as u32 == KEY_EVENT);
    keys.filter_map(|r| {
        // SAFETY: the type says which part of the union is filled.
        let (k, c) = unsafe { (r.Event.KeyEvent, r.Event.KeyEvent.uChar.UnicodeChar) };
        if !k.bKeyDown.as_bool() {
            return None;
        }
        key_of(k.wVirtualKeyCode, char::from_u32(c.into()).unwrap_or('\u{fffd}'), k.dwControlKeyState)
    })
    .collect()
}

/// Whether Ctrl+C was pressed after the line was read and before it became a signal. Takes away what was typed with it.
pub fn ctrl_c_waits() -> bool {
    let Some((h, _)) = std_handle(STD_INPUT_HANDLE) else { return false };
    let yes = waiting_keys(h).contains(&Key::Stop);
    if yes {
        // SAFETY: a console handle.
        let _ = unsafe { FlushConsoleInputBuffer(h) };
    }
    yes
}

fn key_of(code: u16, c: char, state: u32) -> Option<Key> {
    let on = |bits: u32| state & bits != 0;
    let ctrl = on(LEFT_CTRL_PRESSED | RIGHT_CTRL_PRESSED);
    let alt = on(LEFT_ALT_PRESSED | RIGHT_ALT_PRESSED);
    // AltGr is Ctrl and Alt together, and gives @ or € on many keyboards
    if ctrl && !alt || c == '\0' {
        return Some(match (code, ctrl) {
            (0x43, true) => Key::Stop,
            (0x44, true) => Key::Leave,
            (0x4c, true) => Key::Clear,
            (0x41, true) => Key::Home,
            (0x45, true) => Key::End,
            (0x55, true) => Key::CutStart,
            (0x4b, true) => Key::CutEnd,
            (0x57 | 0x08, true) => Key::CutWord,
            (0x25, true) => Key::WordLeft,
            (0x27, true) => Key::WordRight,
            (0x25, false) => Key::Left,
            (0x27, false) => Key::Right,
            (0x26, _) => Key::Up,
            (0x28, _) => Key::Down,
            (0x24, _) => Key::Home,
            (0x23, _) => Key::End,
            (0x2e, _) => Key::Delete,
            _ => return None,
        });
    }
    Some(match c {
        '\r' | '\n' => Key::Enter { more: false },
        '\t' if on(SHIFT_PRESSED) => Key::BackTab,
        '\t' => Key::Tab,
        '\u{8}' => Key::Backspace,
        '\u{1b}' => Key::Escape,
        c if c.is_control() => return None,
        c => Key::Char(c),
    })
}

/// Draws the line in place of the last one.
pub fn draw(s: &Shown) {
    let mut o = String::from("\x1b[?25l\r\x1b[J");
    o += &s.row;
    for l in &s.below {
        o += "\r\n";
        o += l;
    }
    if !s.below.is_empty() {
        o += &format!("\x1b[{}A", s.below.len());
    }
    o += "\r";
    if s.column > 0 {
        o += &format!("\x1b[{}C", s.column);
    }
    o += "\x1b[?25h";
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(o.as_bytes());
    let _ = out.flush();
}

/// Leaves the line as it was typed, without hint and list, and goes to the next row.
pub fn keep(row: &str) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(format!("\r\x1b[J{row}\r\n").as_bytes());
    let _ = out.flush();
}

pub fn clear() {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(b"\x1b[2J\x1b[H");
    let _ = out.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn altgr_types_and_ctrl_commands() {
        assert_eq!(key_of(0x51, '@', LEFT_CTRL_PRESSED | RIGHT_ALT_PRESSED), Some(Key::Char('@')));
        assert_eq!(key_of(0x43, '\u{3}', LEFT_CTRL_PRESSED), Some(Key::Stop));
        assert_eq!(key_of(0x43, 'c', 0), Some(Key::Char('c')));
        assert_eq!(key_of(0x09, '\t', SHIFT_PRESSED), Some(Key::BackTab));
        assert_eq!(key_of(0x25, '\0', RIGHT_CTRL_PRESSED), Some(Key::WordLeft));
        assert_eq!(key_of(0x10, '\0', SHIFT_PRESSED), None);
        // a paste comes without key codes
        assert_eq!(key_of(0, 'ü', 0), Some(Key::Char('ü')));
    }
}
