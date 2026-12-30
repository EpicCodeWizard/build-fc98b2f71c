//! Input like a precision touchpad's and a fast typist's, a Bluetooth link that stalls, and the
//! measurements taken at the phone's end.
#![allow(dead_code)]

pub mod old;

use smooth::{KeyConfig, KeyStream, ScrollConfig, Scroller, Shortcut};
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum In {
    Wheel(i32),
    Pan(i32),
    /// HID usage, down.
    Key(u8, bool),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rep {
    Key([u8; 8]),
    Scroll(i32, i32),
}

pub trait Source {
    /// One credit for everything, given back by a timer when the ack is late. Otherwise one per
    /// kind of report, given back by its ack only.
    const CREDIT_TIMEOUT: bool;
    fn input(&mut self, ev: In, now: u64);
    /// `key`, `scroll`: which kind may go out now.
    fn next(&mut self, now: u64, key: bool, scroll: bool) -> Option<Rep>;
    fn failed(&mut self, r: Rep);
}

/// The crate under test: keys first, then scroll.
pub struct Fixed {
    pub keys: KeyStream,
    pub scroll: Scroller,
    pub refused: usize,
}

impl Fixed {
    pub fn with(shortcuts: &'static [Shortcut], mult: u8) -> Self {
        let mut scroll = Scroller::new(ScrollConfig { wheel_step: 80, pan_step: 200, ..Default::default() });
        scroll.set_multiplier(mult, mult);
        Self { keys: KeyStream::new(KeyConfig { shortcuts, ..Default::default() }), scroll, refused: 0 }
    }
}

impl Source for Fixed {
    const CREDIT_TIMEOUT: bool = false;

    fn input(&mut self, ev: In, now: u64) {
        match ev {
            In::Wheel(d) => self.scroll.wheel(d, now),
            In::Pan(d) => self.scroll.pan(d, now),
            In::Key(u, d) => self.refused += self.keys.key(u, d, now).is_err() as usize,
        }
    }

    fn next(&mut self, now: u64, key: bool, scroll: bool) -> Option<Rep> {
        if let Some(k) = key.then(|| self.keys.next(now)).flatten() {
            return Some(Rep::Key(k));
        }
        scroll.then(|| self.scroll.next(now)).flatten().map(|s| Rep::Scroll(s.wheel as i32, s.pan as i32))
    }

    fn failed(&mut self, r: Rep) {
        match r {
            Rep::Key(_) => self.keys.resend(),
            Rep::Scroll(w, p) => self.scroll.put_back(smooth::Scroll { wheel: w as i8, pan: p as i8 }),
        }
    }
}

/// xorshift64*, so runs repeat.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    pub fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.unit()
    }
    pub fn chance(&mut self, p: f64) -> bool {
        self.unit() < p
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// The link: a connection event every `interval`, except while it stalls.
#[derive(Clone)]
pub struct Link {
    pub interval: u64,
    /// The peripheral serves only every n-th event (latency 4 before tuning: 5).
    pub every: u64,
    /// Reports per connection event.
    pub per_event: usize,
    /// Reports the Bluetooth stack takes before one went out. 0: a notify returns once the report
    /// is on the air.
    pub stack: usize,
    pub stalls: Vec<(u64, u64)>,
    /// Chance that a notify fails.
    pub fail: f64,
}

impl Link {
    pub fn good() -> Self {
        Self { interval: 15_000, every: 1, per_event: 4, stack: 0, stalls: vec![], fail: 0.0 }
    }

    /// 50 to 300 ms stalls, about `per_s` a second.
    pub fn with_stalls(mut self, rng: &mut Rng, until: u64, per_s: f64) -> Self {
        let mut t = 0.0;
        while t < until as f64 {
            t += rng.range(0.3, 1.7) * 1e6 / per_s;
            let d = rng.range(50e3, 300e3);
            self.stalls.push((t as u64, (t + d) as u64));
            t += d;
        }
        self
    }
}

/// Plays `events` through `src` and the link; returns what the phone got and when.
pub fn play<S: Source>(events: &[(u64, In)], src: &mut S, link: &Link, seed: u64) -> Vec<(u64, Rep)> {
    const TICK: u64 = 500;
    let mut rng = Rng::new(seed ^ 0x51);
    let mut out = Vec::new();
    // handed to the Bluetooth thread, then taken by the stack
    let (mut thread, mut stack) = (VecDeque::new(), VecDeque::new());
    // one credit in the earlier app; here one per kind of report
    let (mut in_flight, mut last_send, mut acks) = ([0usize; 2], 0u64, [0usize; 2]);
    let kind = |r: &Rep| (!S::CREDIT_TIMEOUT && matches!(r, Rep::Scroll(..))) as usize;
    let mut i = 0;
    let end = events.last().map_or(0, |e| e.0) + 8_000_000;
    let mut t = 0;
    while t < end {
        while i < events.len() && events[i].0 <= t {
            src.input(events[i].1, t);
            i += 1;
        }
        for (f, a) in in_flight.iter_mut().zip(&mut acks) {
            *f = f.saturating_sub(std::mem::take(a));
        }
        if S::CREDIT_TIMEOUT && t % 50_000 == 0 && in_flight[0] > 0 && t - last_send > 150_000 {
            in_flight = [0; 2];
        }
        loop {
            let free = |k: usize| in_flight[if S::CREDIT_TIMEOUT { 0 } else { k }] < 1;
            if !free(0) && !free(1) {
                break;
            }
            let Some(r) = src.next(t, free(0), free(1)) else { break };
            in_flight[kind(&r)] += 1;
            last_send = t;
            if rng.chance(link.fail) {
                acks[kind(&r)] += 1;
                src.failed(r);
                break;
            }
            thread.push_back(r);
        }
        // the Bluetooth thread: each notify returns before the next is called
        let accept = |stack: &mut VecDeque<Rep>, thread: &mut VecDeque<Rep>, acks: &mut [usize; 2]| {
            while stack.len() < link.stack.max(if S::CREDIT_TIMEOUT { 1 } else { 2 }) {
                let Some(r) = thread.pop_front() else { break };
                acks[kind(&r)] += (link.stack > 0) as usize;
                stack.push_back(r);
            }
        };
        accept(&mut stack, &mut thread, &mut acks);
        let stalled = link.stalls.iter().any(|&(a, b)| (a..b).contains(&t));
        if t % (link.interval * link.every) == 0 && !stalled {
            for _ in 0..link.per_event {
                let Some(r) = stack.pop_front() else { break };
                out.push((t, r));
                acks[kind(&r)] += (link.stack == 0) as usize;
                accept(&mut stack, &mut thread, &mut acks);
            }
        }
        t += TICK;
    }
    out
}

/// A two-finger swipe: ramp up to `peak` raw per 8 ms, hold, lift, and Windows' inertia. `drift`
/// is the share of sideways movement.
pub fn swipe(rng: &mut Rng, start: u64, peak: f64, hold_ms: u64, drift: f64, vertical: bool, inertia: bool) -> Vec<(u64, In)> {
    let mut out = Vec::new();
    let mut t = start as f64;
    let (mut carry, mut carry_side) = (0.0, 0.0);
    let hold = hold_ms as f64 * 1e3;
    let mut bend = 0.0;
    loop {
        let at = t - start as f64;
        let v = if at < 60e3 {
            peak * at / 60e3
        } else if at < hold {
            peak
        } else if inertia {
            peak * (-(at - hold) / 325e3).exp()
        } else {
            break;
        };
        if v.abs() < 0.5 && at >= hold {
            break;
        }
        carry += v * rng.range(0.8, 1.2);
        bend = bend * 0.9 + rng.range(-0.1, 0.1);
        carry_side += v * (drift + if drift > 0.0 { bend * drift } else { 0.0 });
        let (main, side) = (carry.trunc() as i32, carry_side.trunc() as i32);
        carry -= main as f64;
        carry_side -= side as f64;
        let (w, p) = if vertical { (main, side) } else { (side, main) };
        if w != 0 {
            out.push((t as u64, In::Wheel(w)));
        }
        if p != 0 {
            out.push((t as u64, In::Pan(p)));
        }
        t += rng.range(6.5e3, 9.5e3);
    }
    out
}

/// Raw input per axis.
pub fn raw_total(events: &[(u64, In)]) -> (i64, i64) {
    events.iter().fold((0, 0), |(w, p), &(_, e)| match e {
        In::Wheel(d) => (w + d as i64, p),
        In::Pan(d) => (w, p + d as i64),
        In::Key(..) => (w, p),
    })
}

#[derive(Debug, Default, Clone, Copy)]
pub struct ScrollStats {
    /// Units asked for and delivered on the main axis, and delivered on the other.
    pub asked: f64,
    pub got: f64,
    pub leaked: f64,
    /// Most units in one connection event.
    pub peak: f64,
    /// Most units delivered in 45 ms over the most asked for in 45 ms.
    pub jump: f64,
    /// RMS change from one connection event to the next, in units.
    pub jerk: f64,
    /// Delay behind the input, in ms; with a reversal, until the phone turns round.
    pub lag50: f64,
    pub lag95: f64,
    /// Last movement after the last input, in ms.
    pub tail: f64,
}

/// `step`: raw per unit actually sent (multiplier included).
pub fn scroll_stats(events: &[(u64, In)], got: &[(u64, Rep)], step: f64, vertical: bool, interval: u64) -> ScrollStats {
    let asked: Vec<(u64, f64)> = events
        .iter()
        .filter_map(|&(t, e)| match e {
            In::Wheel(d) if vertical => Some((t, d as f64 / step)),
            In::Pan(d) if !vertical => Some((t, d as f64 / step)),
            _ => None,
        })
        .collect();
    let mut slots: Vec<(u64, f64)> = Vec::new();
    let mut leaked = 0.0;
    for &(t, r) in got {
        let Rep::Scroll(w, p) = r else { continue };
        let (main, side) = if vertical { (w, p) } else { (p, w) };
        leaked += side.abs() as f64;
        match slots.last_mut() {
            Some(s) if s.0 == t => s.1 += main as f64,
            _ => slots.push((t, main as f64)),
        }
    }
    slots.retain(|s| s.1 != 0.0);
    let window = |v: &[(u64, f64)]| {
        let (mut a, mut sum, mut best) = (0, 0.0, 0.0f64);
        for b in 0..v.len() {
            sum += v[b].1;
            while v[b].0 - v[a].0 >= 45_000 {
                sum -= v[a].1;
                a += 1;
            }
            best = best.max(f64::abs(sum));
        }
        best
    };
    let mut jerk = (0.0, 0usize);
    if let (Some(&(a, _)), Some(&(b, _))) = (slots.first(), slots.last()) {
        let (mut prev, mut k) = (0.0, 0);
        let mut t = a;
        while t <= b + interval {
            let u = if k < slots.len() && slots[k].0 == t {
                k += 1;
                slots[k - 1].1
            } else {
                0.0
            };
            jerk = (jerk.0 + (u - prev) * (u - prev), jerk.1 + 1);
            prev = u;
            t += interval;
        }
    }
    let mut lags = Vec::new();
    let (mut j, mut sum_in, mut sum_out) = (0, 0.0, 0.0);
    for &(t, u) in &slots {
        for _ in 0..u.abs() as usize {
            sum_out += u.signum();
            while j < asked.len() && f64::abs(sum_in) < f64::abs(sum_out) - 0.5 {
                sum_in += asked[j].1;
                j += 1;
            }
            lags.push((t as f64 - asked[j.saturating_sub(1).min(asked.len() - 1)].0 as f64) / 1e3);
        }
    }
    lags.sort_by(f64::total_cmp);
    // time from the finger turning round to the first unit back; the delay above means nothing then
    let turn = asked.windows(2).find(|w| w[0].1 * w[1].1 < 0.0).map(|w| w[1].0);
    let turned = turn.and_then(|at| {
        let dir = asked[0].1.signum();
        slots.iter().find(|s| s.0 >= at && s.1 * dir < 0.0).map(|s| (s.0 - at) as f64 / 1e3)
    });
    if turned.is_some() {
        lags = turned.into_iter().collect();
    }
    let q = |p: f64| lags.get(((lags.len() as f64 * p) as usize).min(lags.len().saturating_sub(1))).copied().unwrap_or(0.0);
    ScrollStats {
        asked: asked.iter().map(|a| a.1).sum(),
        got: slots.iter().map(|s| s.1).sum(),
        leaked,
        peak: slots.iter().map(|s| s.1.abs()).fold(0.0, f64::max),
        jump: window(&slots) / window(&asked).max(1.0),
        jerk: (jerk.0 / jerk.1.max(1) as f64).sqrt(),
        lag50: q(0.5),
        lag95: q(0.95),
        tail: slots.last().map_or(0.0, |s| s.0 as f64 - asked.last().map_or(0.0, |a| a.0 as f64)) / 1e3,
    }
}

/// A key press as the phone should or does take it: modifiers and usage.
pub type Press = (u8, u8);

/// Fast typing: `cps` presses a second, rollover, capitals with Shift let go early or late, and
/// now and then a shortcut. Returns the transitions and the presses meant, as pressed on the PC.
pub fn typing(rng: &mut Rng, n: usize, cps: f64, shortcuts: f64) -> (Vec<(u64, In)>, Vec<Press>) {
    let mut ev: Vec<(u64, In)> = Vec::new();
    let mut free = [0f64; 256];
    let mut t = 100e3;
    let mut shift_until = 0.0f64;
    let mut quiet = 0.0f64;
    let push = |ev: &mut Vec<(u64, In)>, at: f64, u: u8, d: bool| ev.push((at as u64, In::Key(u, d)));
    for _ in 0..n {
        t += rng.range(0.4, 1.6) * 1e6 / cps;
        let mut key = if rng.chance(0.15) { 0x2C } else { 0x04 + rng.below(26) as u8 };
        while free[key as usize] > t - 5e3 {
            key = 0x04 + rng.below(26) as u8;
        }
        let mut hold = rng.range(45e3, 130e3);
        if rng.chance(shortcuts) {
            // Ctrl, sometimes with Shift, around one key; Ctrl may go first
            t = t.max(shift_until + 10e3).max(quiet + 10e3);
            let with_shift = rng.chance(0.3);
            let k = [0x06, 0x19, 0x1D, 0x50, 0x4F][rng.below(5)];
            t = t.max(free[k as usize] + 5e3);
            push(&mut ev, t, 0xE0, true);
            if with_shift {
                push(&mut ev, t + 8e3, 0xE1, true);
            }
            let down = t + rng.range(15e3, 60e3);
            push(&mut ev, down, k, true);
            let up = down + hold;
            push(&mut ev, up, k, false);
            free[k as usize] = up;
            let mods_up = if rng.chance(0.4) { down + rng.range(10e3, 40e3) } else { up + rng.range(1e3, 30e3) };
            if with_shift {
                push(&mut ev, mods_up, 0xE1, false);
            }
            push(&mut ev, mods_up + 1e3, 0xE0, false);
            t = mods_up + 5e3;
            continue;
        }
        if rng.chance(0.2) && t > shift_until {
            // a capital, or a run of them while Shift stays down
            let run = 1 + rng.below(3);
            t = t.max(quiet);
            push(&mut ev, t, 0xE1, true);
            t += rng.range(8e3, 50e3);
            for k in 0..run {
                let mut key = 0x04 + rng.below(26) as u8;
                while free[key as usize] > t - 5e3 {
                    key = 0x04 + rng.below(26) as u8;
                }
                push(&mut ev, t, key, true);
                push(&mut ev, t + hold, key, false);
                free[key as usize] = t + hold;
                hold = rng.range(45e3, 130e3);
                if k + 1 < run {
                    t += rng.range(0.4, 1.6) * 1e6 / cps;
                }
            }
            // before the letter is up, more often than not
            shift_until = t + if rng.chance(0.6) { rng.range(8e3, 40e3) } else { hold + rng.range(0.0, 20e3) };
            push(&mut ev, shift_until, 0xE1, false);
            t = t.max(shift_until - 20e3);
            quiet = shift_until + 1e3;
            continue;
        }
        push(&mut ev, t, key, true);
        if rng.chance(0.02) {
            // held long enough for Windows to repeat it
            hold = rng.range(600e3, 900e3);
            let mut r = 500e3;
            while r < hold {
                push(&mut ev, t + r, key, true);
                r += 33e3;
            }
        }
        push(&mut ev, t + hold, key, false);
        free[key as usize] = t + hold;
    }
    ev.sort_by_key(|e| e.0);
    let meant = presses_of(&ev);
    (ev, meant)
}

/// When each of them happened.
pub fn press_times(ev: &[(u64, In)]) -> Vec<u64> {
    let mut down = [false; 256];
    let press = |&(t, e): &(u64, In)| match e {
        In::Key(u, d) => {
            let new = d && !down[u as usize] && u < 0xE0;
            down[u as usize] = d;
            new.then_some(t)
        }
        _ => None,
    };
    ev.iter().filter_map(press).collect()
}

/// The presses of a stream of physical transitions, repeats left out.
pub fn presses_of(ev: &[(u64, In)]) -> Vec<Press> {
    let (mut mods, mut down, mut out) = (0u8, [false; 256], Vec::new());
    for &(_, e) in ev {
        let In::Key(u, d) = e else { continue };
        if (0xE0..=0xE7).contains(&u) {
            let bit = 1 << (u - 0xE0);
            mods = if d { mods | bit } else { mods & !bit };
        } else if d && !down[u as usize] {
            out.push((mods, u));
        }
        down[u as usize] = d;
    }
    out
}

/// What a press pressed with Ctrl should become on iOS.
pub fn on_ios((m, u): Press) -> Press {
    let ctrl = m & 0x11 != 0;
    match u {
        0x4F | 0x50 if ctrl => (m & !0x11 | 4, u),
        _ if ctrl => (m & !0x11 | 8, u),
        _ => (m, u),
    }
}

#[derive(Debug, Default, Clone)]
pub struct KeyStats {
    /// When each press arrived.
    pub at: Vec<u64>,
    /// Presses read with the report's own modifier byte, and with the one before it.
    pub presses: Vec<Press>,
    pub presses_late: Vec<Press>,
    /// Presses whose report also changed the modifiers.
    pub mixed: usize,
    /// Reports that changed more than one thing.
    pub merged: usize,
    pub left_down: bool,
}

/// The phone's side: key-downs from successive reports.
pub fn read_keys(got: &[(u64, Rep)]) -> KeyStats {
    let mut s = KeyStats::default();
    let mut prev = [0u8; 8];
    for &(t, r) in got {
        let Rep::Key(r) = r else { continue };
        let new = r[2..].iter().filter(|k| **k > 3 && !prev[2..].contains(k));
        let gone = prev[2..].iter().filter(|k| **k > 3 && !r[2..].contains(k)).count();
        let mut changes = gone + (r[0] != prev[0]) as usize;
        for &k in new {
            s.at.push(t);
            s.presses.push((r[0], k));
            s.presses_late.push((prev[0], k));
            s.mixed += (r[0] != prev[0]) as usize;
            changes += 1;
        }
        s.merged += (changes > 1) as usize;
        prev = r;
    }
    s.left_down = prev != [0; 8];
    s
}

/// Edit distance: presses lost, added or changed.
pub fn errors(want: &[Press], got: &[Press]) -> usize {
    let mut row: Vec<usize> = (0..=got.len()).collect();
    for (i, w) in want.iter().enumerate() {
        let mut diag = std::mem::replace(&mut row[0], i + 1);
        for (j, g) in got.iter().enumerate() {
            let next = (diag + (w != g) as usize).min(row[j] + 1).min(row[j + 1] + 1);
            diag = std::mem::replace(&mut row[j + 1], next);
        }
    }
    row[got.len()]
}
