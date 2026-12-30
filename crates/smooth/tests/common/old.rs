//! The earlier app's coalescer, encoder and send pacing, ported line for line where it matters
//! (no glides, pointer motion or buttons) as the baseline to measure against.

use super::{In, Rep, Source};
use std::collections::VecDeque;

const WHEEL_PER_REPORT: i32 = 2;
const SCROLL_PENDING_CAP: i32 = 8;
const MAX_QUEUE: usize = 128;

#[derive(Clone, Copy, PartialEq)]
enum Rule {
    Pass,
    CtrlToCmd,
    CtrlToCmdShift,
    CtrlToOption,
    AddCmd,
}

fn translate(u: u8, m: u8) -> (u8, Rule) {
    let (ctrl, shift, alt, gui) = (m & 0x11 != 0, m & 0x22 != 0, m & 0x44 != 0, m & 0x88 != 0);
    match u {
        0x4A | 0x4D if ctrl => (if u == 0x4A { 0x52 } else { 0x51 }, Rule::CtrlToCmd),
        0x4A | 0x4D if !alt && !gui => (if u == 0x4A { 0x50 } else { 0x4F }, Rule::AddCmd),
        0x4F | 0x50 | 0x2A | 0x4C if ctrl && !alt => (u, Rule::CtrlToOption),
        0x1C if ctrl && !alt && !shift => (0x1D, Rule::CtrlToCmdShift),
        0x04..=0x27 | 0x2D..=0x38 if ctrl && !alt => (u, Rule::CtrlToCmd),
        _ => (u, Rule::Pass),
    }
}

fn apply(rule: Rule, m: u8) -> u8 {
    let swap = |to: u8| {
        let mut r = m & !0x11;
        r |= if m & 0x01 != 0 { to } else { 0 };
        r | if m & 0x10 != 0 { to << 4 } else { 0 }
    };
    match rule {
        Rule::CtrlToCmd => swap(8),
        Rule::CtrlToCmdShift if m & 0x11 != 0 => swap(8) | 2,
        Rule::CtrlToOption => swap(4),
        Rule::AddCmd => m | 8,
        Rule::Pass | Rule::CtrlToCmdShift => m,
    }
}

#[derive(Clone, Copy)]
struct Held {
    pressed: u8,
    want: u8,
    sent: u8,
    rule: Rule,
}

enum Entry {
    Key([u8; 8]),
    Mouse { wheel: i32, pan: i32 },
}

pub struct Old {
    ios_shortcuts: bool,
    modifiers: u8,
    held: Vec<Held>,
    queue: VecDeque<Entry>,
    wheel: i32,
    pan: i32,
    wheel_acc: i32,
    pan_acc: i32,
    wheel_step: i32,
    pan_step: i32,
    mult: i32,
}

impl Old {
    pub fn new(ios_shortcuts: bool, mult: i32) -> Self {
        Self {
            ios_shortcuts,
            modifiers: 0,
            held: Vec::new(),
            queue: VecDeque::new(),
            wheel: 0,
            pan: 0,
            wheel_acc: 0,
            pan_acc: 0,
            wheel_step: 80,
            pan_step: 200,
            mult,
        }
    }

    fn keyboard_report(&self) -> [u8; 8] {
        let mut p = [0; 8];
        p[0] = apply(self.held.last().map_or(Rule::Pass, |h| h.rule), self.modifiers);
        if self.held.len() > 6 {
            p[2..].fill(1);
        } else {
            for (i, k) in self.held.iter().map(|h| h.sent).filter(|&k| k != 0).enumerate() {
                p[2 + i] = k;
            }
        }
        p
    }

    fn key(&mut self, usage: u8, down: bool) -> bool {
        if (0xE0..=0xE7).contains(&usage) {
            let before = self.modifiers;
            let bit = 1 << (usage - 0xE0);
            self.modifiers = if down { before | bit } else { before & !bit };
            return self.modifiers != before;
        }
        let at = self.held.iter().position(|h| h.pressed == usage);
        match (down, at) {
            (true, None) => {
                let (sent, rule) = if self.ios_shortcuts { translate(usage, self.modifiers) } else { (usage, Rule::Pass) };
                let taken = self.held.iter().any(|h| h.sent == sent);
                self.held.push(Held { pressed: usage, want: sent, sent: if taken { 0 } else { sent }, rule });
                true
            }
            (false, Some(i)) => {
                let gone = self.held.remove(i);
                if gone.sent != 0 {
                    if let Some(h) = self.held.iter_mut().find(|h| h.sent == 0 && h.want == gone.want) {
                        h.sent = gone.want;
                    }
                }
                true
            }
            _ => false,
        }
    }

    fn flush_motion(&mut self) {
        if self.wheel == 0 && self.pan == 0 {
            return;
        }
        let cap = WHEEL_PER_REPORT * self.mult;
        let (w, p) = (self.wheel.clamp(-cap, cap), self.pan.clamp(-cap, cap));
        self.wheel -= w;
        self.pan -= p;
        if let Some(Entry::Mouse { wheel, pan }) = self.queue.back_mut() {
            if (*wheel + w).abs() <= 127 && (*pan + p).abs() <= 127 {
                *wheel += w;
                *pan += p;
                return;
            }
        }
        self.enqueue(Entry::Mouse { wheel: w, pan: p });
    }

    fn enqueue(&mut self, e: Entry) {
        self.queue.push_back(e);
        while self.queue.len() > MAX_QUEUE {
            let same = |a: &Entry, b: &Entry| matches!(a, Entry::Key(_)) == matches!(b, Entry::Key(_));
            let hit = (0..self.queue.len()).find_map(|i| (i + 1..self.queue.len()).find(|&j| same(&self.queue[i], &self.queue[j])).map(|j| (i, j)));
            let Some((i, j)) = hit else { break };
            if let Some(Entry::Mouse { wheel: w, pan: p }) = self.queue.remove(i) {
                if let Some(Entry::Mouse { wheel, pan }) = self.queue.get_mut(j - 1) {
                    *wheel = (*wheel + w).clamp(-127, 127);
                    *pan = (*pan + p).clamp(-127, 127);
                }
            }
        }
    }
}

impl Source for Old {
    /// One credit, given back by the ack, or by a timer once the last send is 150 ms old.
    const CREDIT_TIMEOUT: bool = true;

    fn input(&mut self, ev: In, _now: u64) {
        let cap = SCROLL_PENDING_CAP * self.mult;
        match ev {
            In::Wheel(raw) => {
                self.wheel_acc += raw * self.mult;
                let units = self.wheel_acc / self.wheel_step;
                self.wheel_acc -= units * self.wheel_step;
                self.wheel = (self.wheel + units).clamp(-cap, cap);
            }
            In::Pan(raw) => {
                self.pan_acc += raw * self.mult;
                let units = self.pan_acc / self.pan_step;
                self.pan_acc -= units * self.pan_step;
                self.pan = (self.pan + units).clamp(-cap, cap);
            }
            In::Key(usage, down) => {
                self.flush_motion();
                if self.key(usage, down) {
                    self.enqueue(Entry::Key(self.keyboard_report()));
                }
            }
        }
    }

    fn next(&mut self, _now: u64, _key: bool, _scroll: bool) -> Option<Rep> {
        self.flush_motion();
        Some(match self.queue.pop_front()? {
            Entry::Key(r) => Rep::Key(r),
            Entry::Mouse { wheel, pan } => Rep::Scroll(wheel.clamp(-127, 127), pan.clamp(-127, 127)),
        })
    }

    /// A failed notify was logged and acknowledged like any other.
    fn failed(&mut self, _r: Rep) {}
}

/// What reached the encoder when Windows drops the keyboard hook at `gone_at` and the raw input
/// fallback has to notice. `fixed`: without its 100 ms rule.
pub fn through_a_lost_hook(events: &[(u64, In)], gone_at: u64, fixed: bool) -> Vec<(u64, In)> {
    const KEY_LEAK_US: u64 = 100_000;
    let (mut alive, mut last_hook) = (true, 0);
    let mut held = [false; 256];
    let mut out = Vec::new();
    for &(t, ev) in events {
        let In::Key(usage, down) = ev else { continue };
        if t >= gone_at && alive && last_hook < gone_at {
            alive = false;
        }
        if alive {
            last_hook = t;
        } else {
            if !fixed && t - last_hook <= KEY_LEAK_US {
                continue;
            }
            // a press is down in the async state while it is handled; a release must be held here
            if !down && !held[usage as usize] {
                continue;
            }
            // forwarded from raw input, then the hook is installed again
            alive = true;
            last_hook = t;
        }
        held[usage as usize] = down;
        out.push((t, ev));
    }
    out
}
