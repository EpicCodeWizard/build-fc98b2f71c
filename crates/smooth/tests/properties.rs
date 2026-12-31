//! What must hold for any input over any link.

mod common;

use common::{old::*, *};
use smooth::{KeyConfig, KeyStream, ScrollConfig, Scroller, WINDOWS_TO_IOS};

/// What a press should become, written out apart from the crate's table.
fn translated(m: u8, u: u8) -> Press {
    let (ctrl, shift, alt, cmd) = (m & 0x11 != 0, m & 0x22 != 0, m & 0x44 != 0, m & 0x88 != 0);
    let bare = m & !0x11;
    match u {
        0x4A if ctrl && !alt => (bare | 8, 0x52),
        0x4D if ctrl && !alt => (bare | 8, 0x51),
        0x4A if !ctrl && !alt && !cmd => (m | 8, 0x50),
        0x4D if !ctrl && !alt && !cmd => (m | 8, 0x4F),
        0x4F | 0x50 | 0x2A | 0x4C if ctrl && !alt => (bare | 4, u),
        0x1C if ctrl && !alt && !shift => (bare | 8 | 2, 0x1D),
        0x04..=0x27 | 0x2D..=0x38 if ctrl && !alt => (bare | 8, u),
        _ => (m, u),
    }
}

/// Keys at random, modifiers as often as letters, any number down at once.
fn chaos(rng: &mut Rng, n: usize) -> Vec<(u64, In)> {
    const KEYS: [u8; 20] = [4, 5, 6, 7, 8, 9, 10, 0x1C, 0x1D, 0x19, 0x2A, 0x2B, 0x2C, 0x4A, 0x4C, 0x4D, 0x4F, 0x50, 0x52, 0x1E];
    let mut down = [false; 256];
    let mut t = 0;
    let mut out = Vec::new();
    for _ in 0..n {
        t += rng.below(60_000) as u64;
        let u = if rng.chance(0.3) { 0xE0 + rng.below(8) as u8 } else { KEYS[rng.below(KEYS.len())] };
        // mostly real transitions, some repeats and stray releases
        let d = if rng.chance(0.9) { !down[u as usize] } else { down[u as usize] };
        down[u as usize] = d;
        out.push((t, In::Key(u, d)));
    }
    for u in 4..=255u8 {
        if down[u as usize] {
            out.push((t + 1_000, In::Key(u, false)));
        }
    }
    out
}

#[test]
fn any_keys_over_any_link_arrive_whole_and_in_order() {
    for seed in 0..300 {
        let mut rng = Rng::new(seed + 1);
        let ev = chaos(&mut rng, 200);
        let mut link = Link { stack: rng.below(5), per_event: 1 + rng.below(4), fail: 0.05, ..Link::good() };
        link = link.with_stalls(&mut rng, ev.last().unwrap().0, 1.5);
        for table in [&[][..], WINDOWS_TO_IOS] {
            let mut src = Fixed::with(table, 1);
            let s = read_keys(&play(&ev, &mut src, &link, seed));
            let want: Vec<Press> = presses_of(&ev).into_iter().map(|(m, u)| if table.is_empty() { (m, u) } else { translated(m, u) }).collect();
            assert_eq!(src.refused, 0);
            assert_eq!(s.presses, want, "seed {seed}");
            assert_eq!(s.presses_late, want, "seed {seed}: the modifiers were not there first");
            assert_eq!(s.merged, 0, "seed {seed}");
            assert!(!s.left_down, "seed {seed}");
        }
    }
}

#[test]
fn fast_typing_arrives_as_typed() {
    for seed in 0..60 {
        let mut rng = Rng::new(seed + 900);
        let (ev, meant) = typing(&mut rng, 200, 18.0, 0.1);
        let link = Link::good().with_stalls(&mut rng, ev.last().unwrap().0, 2.0);
        let s = read_keys(&play(&ev, &mut Fixed::with(WINDOWS_TO_IOS, 1), &link, seed));
        assert_eq!(s.presses, meant.into_iter().map(on_ios).collect::<Vec<_>>());
    }
}

#[test]
fn any_usage_and_any_end_leave_nothing_down() {
    for seed in 0..500 {
        let mut rng = Rng::new(seed + 5);
        let mut s = KeyStream::new(KeyConfig { shortcuts: WINDOWS_TO_IOS, ..Default::default() });
        let mut last = [0; 8];
        for i in 0..2_000 {
            let _ = s.key(rng.next() as u8, rng.chance(0.6), i);
            if rng.chance(0.4) {
                last = s.next(i).unwrap_or(last);
            }
            if rng.chance(0.001) {
                s.abort();
            }
        }
        match seed % 3 {
            0 => s.finish(9_000),
            1 => s.abort(),
            _ => {
                s.resync(9_000, |_| false);
            }
        }
        let mut n = 0;
        while let Some(r) = s.next(9_000) {
            last = r;
            n += 1;
            assert!(n < 2_000, "never settles");
        }
        assert_eq!(last, [0; 8]);
        assert!(!s.pending());
    }
}

#[test]
fn releases_lost_with_the_hook_are_recovered() {
    for seed in 0..200 {
        let mut rng = Rng::new(seed + 40);
        let ev = chaos(&mut rng, 100);
        let mut s = KeyStream::new(KeyConfig::default());
        let mut real = [false; 256];
        for &(t, e) in &ev {
            let In::Key(u, d) = e else { continue };
            real[u as usize] = d;
            if rng.chance(0.8) {
                let _ = s.key(u, d, t);
            }
            if rng.chance(0.05) {
                s.resync(t, |u| real[u as usize]);
                while s.next(t).is_some() {}
                let mods = (0..8).filter(|b| real[0xE0 + b]).fold(0, |m, b| m | 1 << b);
                let sent = s.report();
                assert_eq!(sent[0] & mods, mods);
                // Ctrl and Cmd may outlive their release while the key pressed with them is down
                let extra = sent[0] & !mods;
                assert!(extra == 0 || extra & !0x99 == 0 && sent[2] != 0);
                assert!(s.report()[2..].iter().all(|&k| k == 0 || real[k as usize]));
            }
        }
    }
}

#[test]
fn scroll_distance_is_exact_and_reports_are_bounded() {
    for seed in 0..400 {
        let mut rng = Rng::new(seed + 11);
        let mult = [1u8, 8][rng.below(2)];
        let step = [40, 80, 120, 200][rng.below(4)];
        let mut s = Scroller::new(ScrollConfig { wheel_step: step, pan_step: step, max_units: 6, axis_lock: false, gap: 10_000 });
        s.set_multiplier(mult, mult);
        let (mut raw, mut sent) = ([0i64; 2], [0i64; 2]);
        let mut now = 0;
        let mut take = |s: &mut Scroller, now: u64, rng: &mut Rng| {
            if let Some(r) = s.next(now) {
                if rng.chance(0.05) {
                    return s.put_back(r);
                }
                // gaps of up to 40 ms count as a slower link, which gets larger reports
                let most = 6 * mult as i64 * 2;
                assert!((r.wheel as i64).abs() <= most && (r.pan as i64).abs() <= most, "{r:?}");
                sent[0] += r.wheel as i64;
                sent[1] += r.pan as i64;
            }
        };
        for _ in 0..500 {
            now += 1_000 + rng.below(20_000) as u64;
            let size = [5.0, 60.0, 400.0][rng.below(3)];
            let (w, p) = (rng.range(-size, size) as i32, rng.range(-size * 0.3, size) as i32);
            s.wheel(w, now);
            s.pan(p, now);
            raw = [raw[0] + w as i64, raw[1] + p as i64];
            if rng.chance(0.7) {
                take(&mut s, now, &mut rng);
            }
        }
        let mut n = 0;
        while s.pending() {
            now += 15_000;
            take(&mut s, now, &mut rng);
            n += 1;
            assert!(n < 5_000, "never settles");
        }
        for (r, u) in raw.iter().zip(sent) {
            assert!((r * mult as i64 - u * step as i64).abs() <= step as i64, "seed {seed}: {r} raw, {u} units");
        }
    }
}

#[test]
fn a_steady_link_never_gets_more_than_the_limit() {
    for mult in [1u8, 8] {
        let mut s = Scroller::new(ScrollConfig { max_units: 4, ..Default::default() });
        s.set_multiplier(mult, mult);
        let mut most = 0;
        for i in 0..200u64 {
            s.wheel(5_000, i * 15_000);
            most = most.max(s.next(i * 15_000).map_or(0, |r| r.wheel));
        }
        assert_eq!(most as u8, 4 * mult);
    }
}

#[test]
fn extreme_deltas_do_not_overflow() {
    let mut s = Scroller::new(ScrollConfig { wheel_step: 0, pan_step: i32::MAX, max_units: i32::MAX, axis_lock: true, gap: 0 });
    s.set_multiplier(255, 0);
    for i in 0..1_000u64 {
        s.wheel(if i % 3 == 0 { i32::MIN } else { i32::MAX }, i * i);
        s.pan(i32::MIN, u64::MAX - i);
        s.next(i);
    }
}

/// The comparison the report quotes: a stall no longer turns into a jump or lost distance.
#[test]
fn stalls_neither_lose_distance_nor_jump() {
    let (mut old, mut new) = (0.0, 0.0);
    for seed in 0..40 {
        let mut rng = Rng::new(seed + 1);
        let ev = swipe(&mut rng, 0, 40.0, 400, 0.0, true, true);
        let link = Link::good().with_stalls(&mut rng, 4_000_000, 2.0);
        let a = scroll_stats(&ev, &play(&ev, &mut Old::new(false, 8), &link, seed), 10.0, true, 15_000);
        let b = scroll_stats(&ev, &play(&ev, &mut Fixed::with(&[], 8), &link, seed), 10.0, true, 15_000);
        assert!((b.got - b.asked).abs() <= 1.0, "{b:?}");
        old += a.jerk / 40.0;
        new += b.jerk / 40.0;
    }
    assert!(new < old * 0.6, "{old} {new}");
}

#[test]
fn sideways_drift_stays_out() {
    for seed in 0..40 {
        for vertical in [true, false] {
            let ev = swipe(&mut Rng::new(seed + 1), 0, 60.0, 400, 0.15, vertical, true);
            let s = scroll_stats(&ev, &play(&ev, &mut Fixed::with(&[], 1), &Link::good(), seed), if vertical { 80.0 } else { 200.0 }, vertical, 15_000);
            assert_eq!(s.leaked, 0.0);
            assert!((s.got - s.asked).abs() <= 1.0);
        }
    }
}
