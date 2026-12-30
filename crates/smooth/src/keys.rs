//! Key transitions as 8-byte keyboard reports.
//!
//! Every report changes one thing: the modifier byte or one key. So a modifier is always on the
//! phone before the key it applies to, whatever order the phone reads a report in, and no press or
//! release can hide inside another. The phone repeats held keys itself; repeats from the PC are
//! ignored.

use crate::Micros;

/// `[modifiers][0][six key usages]`, without the report ID.
pub type KeyReport = [u8; 8];

/// Bits of the modifier byte (usages 0xE0..=0xE7).
pub mod modifier {
    pub const LCTRL: u8 = 0x01;
    pub const LSHIFT: u8 = 0x02;
    pub const LALT: u8 = 0x04;
    pub const LCMD: u8 = 0x08;
    pub const CTRL: u8 = 0x11;
    pub const SHIFT: u8 = 0x22;
    pub const ALT: u8 = 0x44;
    pub const CMD: u8 = 0x88;
}
use modifier::*;

const SLOTS: usize = 6;
const QUEUE: usize = 256;

/// How a key pressed with some modifiers is sent instead. The first match in the table wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shortcut {
    /// Usages it applies to, inclusive.
    pub keys: (u8, u8),
    /// At least one of these is down; 0 asks for nothing.
    pub with: u8,
    /// None of these is down.
    pub without: u8,
    /// The usage to send, 0 for the same.
    pub send: u8,
    /// Modifiers taken away and added while it is held.
    pub remove: u8,
    pub add: u8,
}

const fn sc(keys: (u8, u8), with: u8, without: u8, send: u8, remove: u8, add: u8) -> Shortcut {
    Shortcut { keys, with, without, send, remove, add }
}

/// Windows editing habits on iOS: Ctrl+letter as Cmd+letter, Ctrl+Y as redo, word moves with
/// Option, Home and End as the line's edges. Ctrl with Alt is left alone: it is AltGr.
pub const WINDOWS_TO_IOS: &[Shortcut] = &[
    sc((0x4A, 0x4A), CTRL, ALT, 0x52, CTRL, LCMD),            // Ctrl+Home: Cmd+Up
    sc((0x4D, 0x4D), CTRL, ALT, 0x51, CTRL, LCMD),            // Ctrl+End: Cmd+Down
    sc((0x4A, 0x4A), 0, CTRL | ALT | CMD, 0x50, 0, LCMD),     // Home: Cmd+Left
    sc((0x4D, 0x4D), 0, CTRL | ALT | CMD, 0x4F, 0, LCMD),     // End: Cmd+Right
    sc((0x4F, 0x50), CTRL, ALT, 0, CTRL, LALT),               // Ctrl+arrow: by word
    sc((0x2A, 0x2A), CTRL, ALT, 0, CTRL, LALT),               // Ctrl+Backspace
    sc((0x4C, 0x4C), CTRL, ALT, 0, CTRL, LALT),               // Ctrl+Delete
    sc((0x1C, 0x1C), CTRL, ALT | SHIFT, 0x1D, CTRL, LCMD | LSHIFT), // Ctrl+Y: Cmd+Shift+Z
    sc((0x04, 0x27), CTRL, ALT, 0, CTRL, LCMD),               // letters and digits
    sc((0x2D, 0x38), CTRL, ALT, 0, CTRL, LCMD),               // punctuation
];

/// The queue is full. The press was not taken, and its release will be ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Full;

#[derive(Debug, Clone, Copy)]
pub struct KeyConfig {
    pub shortcuts: &'static [Shortcut],
    /// Least time between two reports. Set it to the connection interval, so a press and its
    /// release never land in the same connection event.
    pub gap: Micros,
    /// What each modifier bit is sent as, lowest bit first, for a phone that has them swapped.
    pub modifier_map: [u8; 8],
    /// A key whose repeats stop for this long without a release is let go of by
    /// [`KeyStream::expire`]. Only for a real keyboard's stream: other input never repeats.
    pub stuck_after: Option<Micros>,
}

impl Default for KeyConfig {
    fn default() -> Self {
        Self { shortcuts: &[], gap: 0, modifier_map: [1, 2, 4, 8, 16, 32, 64, 128], stuck_after: None }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Held {
    pressed: u8,
    sent: u8,
    /// Modifiers that stay down until this key is up: letting Cmd go first would have the phone
    /// repeat the key as text.
    owns: u8,
}

/// How the pressed modifiers currently look to the phone.
#[derive(Debug, Clone, Copy)]
struct Lens {
    remove: u8,
    add: u8,
}

#[derive(Debug, Clone)]
pub struct KeyStream {
    cfg: KeyConfig,
    /// Modifiers a shortcut may replace. They stay unsent until a key settles what they mean.
    undecided: u8,
    queue: [(u8, bool); QUEUE],
    head: usize,
    len: usize,
    /// What is down on the PC, by usage, as of the newest transition.
    down: [u64; 4],
    /// The rest is as of the reports sent.
    mods: u8,
    lens: Option<Lens>,
    held: [Held; SLOTS],
    held_len: usize,
    sent_mods: u8,
    clearing: bool,
    resend: bool,
    sent_at: Option<Micros>,
    last_press: Option<(u8, Micros)>,
}

fn modifier_bit(usage: u8) -> Option<u8> {
    (0xE0..=0xE7).contains(&usage).then(|| 1 << (usage - 0xE0))
}

impl KeyStream {
    pub fn new(cfg: KeyConfig) -> Self {
        let mut s = Self {
            cfg,
            undecided: 0,
            queue: [(0, false); QUEUE],
            head: 0,
            len: 0,
            down: [0; 4],
            mods: 0,
            lens: None,
            held: [Held::default(); SLOTS],
            held_len: 0,
            sent_mods: 0,
            clearing: false,
            resend: false,
            sent_at: None,
            last_press: None,
        };
        s.set_shortcuts(cfg.shortcuts);
        s
    }

    /// From the next press on; keys already down keep what they were sent as.
    pub fn set_shortcuts(&mut self, table: &'static [Shortcut]) {
        self.cfg.shortcuts = table;
        self.undecided = table.iter().fold(0, |m, r| m | r.remove);
    }

    pub fn is_down(&self, usage: u8) -> bool {
        self.down[usage as usize / 64] >> (usage % 64) & 1 != 0
    }

    /// One transition of a physical key, by HID usage, modifiers included. `Ok(false)` for what
    /// changes nothing: a repeat, or the release of a key that was not down.
    pub fn key(&mut self, usage: u8, down: bool, now: Micros) -> Result<bool, Full> {
        if usage < 4 {
            return Ok(false); // none and the error codes
        }
        if down && modifier_bit(usage).is_none() {
            self.last_press = Some((usage, now));
        }
        if self.is_down(usage) == down {
            return Ok(false);
        }
        if down {
            // room is kept for the release of everything that is down
            let releases = self.down.iter().map(|w| w.count_ones() as usize).sum::<usize>() + 1;
            if self.len + 1 + releases > QUEUE {
                return Err(Full);
            }
        } else if self.last_press.is_some_and(|(u, _)| u == usage) {
            self.last_press = None;
        }
        self.down[usage as usize / 64] ^= 1 << (usage % 64);
        self.queue[(self.head + self.len) % QUEUE] = (usage, down);
        self.len += 1;
        Ok(true)
    }

    /// Checks the keys against the system's own state: lets go of those that are up, and takes
    /// over modifiers that were already down. After a hook was replaced, the lock screen, and when
    /// forwarding starts. Returns how many were wrong.
    pub fn resync(&mut self, now: Micros, is_down: impl Fn(u8) -> bool) -> usize {
        let mut n = 0;
        for usage in 4..=0xFFu8 {
            let up = self.is_down(usage) && !is_down(usage);
            let missed = modifier_bit(usage).is_some() && !self.is_down(usage) && is_down(usage);
            if up || missed {
                n += (self.key(usage, missed, now) == Ok(true)) as usize;
            }
        }
        n
    }

    /// Lets go of a key whose release got lost: the last key pressed repeats until it is up.
    pub fn expire(&mut self, now: Micros) -> bool {
        let (Some(limit), Some((usage, at))) = (self.cfg.stuck_after, self.last_press) else { return false };
        now.saturating_sub(at) > limit && self.key(usage, false, now) == Ok(true)
    }

    /// Releases everything after what is queued: the normal end, nothing typed is lost.
    pub fn finish(&mut self, now: Micros) {
        for usage in 4..=0xFF {
            let _ = self.key(usage, false, now);
        }
    }

    /// Forgets what is queued and releases what the phone holds: keys, then modifiers.
    pub fn abort(&mut self) {
        self.len = 0;
        self.down = [0; 4];
        self.mods = 0;
        self.lens = None;
        self.clearing = true;
        self.last_press = None;
    }

    /// The last report did not reach the phone: the next one repeats it.
    pub fn resend(&mut self) {
        self.resend = true;
    }

    /// Whether `next` has something to send, now or once the gap is over.
    pub fn pending(&self) -> bool {
        self.resend || self.clearing || self.len > 0 || self.wanted() != self.sent_mods
    }

    /// The next report; `None` when there is none or the last went out less than a gap ago.
    pub fn next(&mut self, now: Micros) -> Option<KeyReport> {
        if self.sent_at.is_some_and(|at| now.saturating_sub(at) < self.cfg.gap) {
            return None;
        }
        if !std::mem::take(&mut self.resend) && !self.step() {
            return None;
        }
        self.sent_at = Some(now);
        Some(self.report())
    }

    /// When `next` may answer again.
    pub fn ready_at(&self) -> Micros {
        self.sent_at.map_or(0, |at| at + self.cfg.gap)
    }

    /// What the phone was last told.
    pub fn report(&self) -> KeyReport {
        let mut r = [0; 8];
        for (bit, &to) in self.cfg.modifier_map.iter().enumerate() {
            if self.sent_mods >> bit & 1 != 0 {
                r[0] |= to;
            }
        }
        for (slot, h) in r[2..].iter_mut().zip(&self.held[..self.held_len]) {
            *slot = h.sent;
        }
        r
    }

    fn wanted(&self) -> u8 {
        let base = match self.lens {
            Some(l) => (self.mods & !l.remove) | l.add,
            None => self.mods & !self.undecided,
        };
        self.held[..self.held_len].iter().fold(base, |m, h| m | h.owns)
    }

    /// Makes the next single change. False when there is none.
    fn step(&mut self) -> bool {
        if std::mem::take(&mut self.clearing) && std::mem::take(&mut self.held_len) > 0 {
            return true;
        }
        loop {
            let wanted = self.wanted();
            if wanted != self.sent_mods {
                self.sent_mods = wanted;
                return true;
            }
            if self.len == 0 {
                return false;
            }
            let (usage, down) = self.queue[self.head];
            if let Some(bit) = modifier_bit(usage) {
                self.pop();
                self.mods = if down { self.mods | bit } else { self.mods & !bit };
                if self.mods & self.undecided == 0 {
                    self.lens = None;
                }
            } else if down {
                self.press(usage);
                return true;
            } else {
                self.pop();
                if let Some(i) = self.held[..self.held_len].iter().position(|h| h.pressed == usage) {
                    self.let_go(i);
                    return true;
                }
                // else it was let go of early, below
            }
        }
    }

    /// One change towards `usage` being down. It leaves the queue with the change that presses it.
    fn press(&mut self, usage: u8) {
        let rule = self.cfg.shortcuts.iter().find(|r| {
            (r.keys.0..=r.keys.1).contains(&usage) && (r.with == 0 || self.mods & r.with != 0) && self.mods & r.without == 0
        });
        let (sent, lens) = match rule {
            Some(r) => (if r.send == 0 { usage } else { r.send }, Lens { remove: r.remove, add: r.add }),
            None => (usage, Lens { remove: 0, add: 0 }),
        };
        let mods = (self.mods & !lens.remove) | lens.add;
        // in the way: a key with modifiers this one must not have, or the same usage from another key
        let blocker = self.held[..self.held_len].iter().position(|h| h.owns & !mods != 0 || h.sent == sent);
        if let Some(i) = blocker.or((self.held_len == SLOTS).then_some(0)) {
            return self.let_go(i);
        }
        self.lens = Some(lens);
        if mods != self.sent_mods {
            self.sent_mods = mods;
            return;
        }
        self.pop();
        let owns = if rule.is_some() { lens.add } else { mods & (CTRL | CMD) };
        self.held[self.held_len] = Held { pressed: usage, sent, owns };
        self.held_len += 1;
        // only a held Ctrl keeps its meaning; what this key alone added is in `owns`
        if self.mods & self.undecided == 0 {
            self.lens = None;
        }
    }

    fn let_go(&mut self, i: usize) {
        self.held.copy_within(i + 1..self.held_len, i);
        self.held_len -= 1;
        // redo's Shift goes with its key; Cmd stays for the next one while Ctrl is down
        if let Some(l) = &mut self.lens {
            l.add &= !SHIFT;
        }
    }

    fn pop(&mut self) {
        self.head = (self.head + 1) % QUEUE;
        self.len -= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: u8 = 0x04;
    const B: u8 = 0x05;
    const C: u8 = 0x06;
    const L_CTRL: u8 = 0xE0;
    const L_SHIFT: u8 = 0xE1;
    const R_ALT: u8 = 0xE6;
    const L_WIN: u8 = 0xE3;

    fn ios() -> KeyStream {
        KeyStream::new(KeyConfig { shortcuts: WINDOWS_TO_IOS, ..Default::default() })
    }

    /// `(modifiers, keys)` of every report.
    fn drain(s: &mut KeyStream) -> Vec<(u8, Vec<u8>)> {
        std::iter::from_fn(|| s.next(0)).map(|r| (r[0], r[2..].iter().copied().filter(|&k| k != 0).collect())).collect()
    }

    fn feed(s: &mut KeyStream, keys: &[(u8, bool)]) -> Vec<(u8, Vec<u8>)> {
        for &(u, d) in keys {
            assert_eq!(s.key(u, d, 0), Ok(true));
        }
        drain(s)
    }

    #[test]
    fn shift_is_down_before_the_letter_and_up_after_it() {
        let mut s = KeyStream::new(KeyConfig::default());
        let r = feed(&mut s, &[(L_SHIFT, true), (A, true), (L_SHIFT, false), (B, true), (A, false), (B, false)]);
        assert_eq!(r, [(2, vec![]), (2, vec![A]), (0, vec![A]), (0, vec![A, B]), (0, vec![B]), (0, vec![])]);
        assert!(!s.pending());
    }

    #[test]
    fn ctrl_c_is_cmd_c_and_ctrl_never_shows() {
        let mut s = ios();
        let r = feed(&mut s, &[(L_CTRL, true), (C, true), (C, false), (L_CTRL, false)]);
        assert_eq!(r, [(8, vec![]), (8, vec![C]), (8, vec![]), (0, vec![])]);
    }

    #[test]
    fn cmd_outlives_ctrl_until_the_key_is_up() {
        let mut s = ios();
        let r = feed(&mut s, &[(L_CTRL, true), (C, true), (L_CTRL, false), (C, false)]);
        assert_eq!(r, [(8, vec![]), (8, vec![C]), (8, vec![]), (0, vec![])]);
    }

    #[test]
    fn a_letter_typed_over_a_held_shortcut_is_plain() {
        let mut s = ios();
        let r = feed(&mut s, &[(L_CTRL, true), (C, true), (L_CTRL, false), (A, true), (C, false), (A, false)]);
        assert_eq!(r, [(8, vec![]), (8, vec![C]), (8, vec![]), (0, vec![]), (0, vec![A]), (0, vec![])]);
    }

    #[test]
    fn redo_word_moves_and_line_edges() {
        let mut s = ios();
        let tap = |k| [(L_CTRL, true), (k, true), (k, false), (L_CTRL, false)];
        assert_eq!(feed(&mut s, &tap(0x1C)), [(10, vec![]), (10, vec![0x1D]), (10, vec![]), (8, vec![]), (0, vec![])]);
        assert_eq!(feed(&mut s, &tap(0x50)), [(4, vec![]), (4, vec![0x50]), (4, vec![]), (0, vec![])]);
        assert_eq!(feed(&mut s, &tap(0x4A)), [(8, vec![]), (8, vec![0x52]), (8, vec![]), (0, vec![])]);
        assert_eq!(feed(&mut s, &[(0x4A, true), (0x4A, false)]), [(8, vec![]), (8, vec![0x50]), (8, vec![]), (0, vec![])]);
        // Ctrl+Shift+Right selects by word
        let r = feed(&mut s, &[(L_CTRL, true), (L_SHIFT, true), (0x4F, true), (0x4F, false), (L_SHIFT, false), (L_CTRL, false)]);
        assert_eq!(r[1..3], [(6, vec![]), (6, vec![0x4F])]);
        assert_eq!(r.last(), Some(&(0, vec![])));
    }

    #[test]
    fn altgr_win_and_ctrl_tab_pass() {
        let mut s = ios();
        let r = feed(&mut s, &[(R_ALT, true), (0x14, true), (0x14, false), (R_ALT, false)]);
        assert_eq!(r[1], (0x40, vec![0x14]));
        let r = feed(&mut s, &[(L_CTRL, true), (R_ALT, true), (0x14, true), (0x14, false), (R_ALT, false), (L_CTRL, false)]);
        assert!(r.contains(&(0x41, vec![0x14])));
        let r = feed(&mut s, &[(L_WIN, true), (C, true), (C, false), (L_WIN, false)]);
        assert_eq!(r[1], (8, vec![C]));
        let r = feed(&mut s, &[(L_CTRL, true), (0x2B, true), (0x2B, false), (L_CTRL, false)]);
        assert_eq!(r, [(1, vec![]), (1, vec![0x2B]), (1, vec![]), (0, vec![])]);
    }

    #[test]
    fn a_seventh_key_takes_the_oldest_ones_place() {
        let mut s = KeyStream::new(KeyConfig::default());
        let keys: Vec<_> = (0..7).map(|i| (A + i, true)).collect();
        let r = feed(&mut s, &keys);
        assert_eq!(r.last(), Some(&(0, (A + 1..A + 7).collect())));
        let ups: Vec<_> = (0..7).map(|i| (A + i, false)).collect();
        assert_eq!(feed(&mut s, &ups).last(), Some(&(0, vec![])));
    }

    #[test]
    fn repeats_and_strays_change_nothing() {
        let mut s = KeyStream::new(KeyConfig::default());
        assert_eq!(s.key(A, false, 0), Ok(false));
        assert_eq!(s.key(A, true, 0), Ok(true));
        assert_eq!(s.key(A, true, 0), Ok(false));
        assert_eq!(s.key(1, true, 0), Ok(false));
        assert_eq!(drain(&mut s).len(), 1);
    }

    #[test]
    fn a_full_queue_refuses_presses_but_never_releases() {
        let mut s = KeyStream::new(KeyConfig::default());
        s.key(L_SHIFT, true, 0).unwrap();
        let mut taken = 0;
        while s.key(A, true, 0).is_ok() {
            taken += 1;
            assert_eq!(s.key(A, false, 0), Ok(true));
        }
        assert_eq!(s.key(A, false, 0), Ok(false), "the refused press has no release");
        assert_eq!(s.key(L_SHIFT, false, 0), Ok(true));
        let r = drain(&mut s);
        assert_eq!(r.iter().filter(|(m, k)| *m == 2 && k == &[A]).count(), taken);
        assert_eq!(r.last(), Some(&(0, vec![])));
    }

    #[test]
    fn finish_keeps_the_text_abort_does_not() {
        let mut s = KeyStream::new(KeyConfig::default());
        s.key(L_SHIFT, true, 0).unwrap();
        s.key(A, true, 0).unwrap();
        let mut t = s.clone();
        s.finish(0);
        assert_eq!(drain(&mut s), [(2, vec![]), (2, vec![A]), (2, vec![]), (0, vec![])]);
        t.next(0);
        t.next(0);
        t.key(B, true, 0).unwrap();
        t.abort();
        assert_eq!(drain(&mut t), [(2, vec![]), (0, vec![])]);
        assert!(!t.pending());
    }

    #[test]
    fn resync_drops_lost_keys_and_adopts_held_modifiers() {
        let mut s = KeyStream::new(KeyConfig::default());
        s.key(A, true, 0).unwrap();
        drain(&mut s);
        assert_eq!(s.resync(0, |u| u == L_SHIFT), 2);
        assert_eq!(drain(&mut s), [(0, vec![]), (2, vec![])]);
    }

    #[test]
    fn a_key_that_stops_repeating_expires() {
        let mut s = KeyStream::new(KeyConfig { stuck_after: Some(1_500_000), ..Default::default() });
        s.key(A, true, 0).unwrap();
        s.key(A, true, 500_000).unwrap();
        assert!(!s.expire(1_900_000));
        assert!(s.expire(2_100_000));
        assert!(!s.expire(9_000_000));
        assert_eq!(drain(&mut s).last(), Some(&(0, vec![])));
    }

    #[test]
    fn gap_resend_and_swapped_modifiers() {
        let mut modifier_map = KeyConfig::default().modifier_map;
        modifier_map.swap(0, 3);
        let mut s = KeyStream::new(KeyConfig { shortcuts: WINDOWS_TO_IOS, gap: 15_000, modifier_map, ..Default::default() });
        s.key(L_CTRL, true, 0).unwrap();
        s.key(C, true, 0).unwrap();
        assert_eq!(s.next(0), Some([1, 0, 0, 0, 0, 0, 0, 0]));
        assert_eq!(s.next(10_000), None);
        s.resend();
        assert_eq!(s.next(s.ready_at()), Some([1, 0, 0, 0, 0, 0, 0, 0]));
        assert_eq!(s.next(30_000), Some([1, 0, C, 0, 0, 0, 0, 0]));
    }
}
