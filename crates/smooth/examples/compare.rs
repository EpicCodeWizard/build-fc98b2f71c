//! The earlier app's input path against this crate, over a simulated link:
//! `cargo run --release -p smooth --example compare`

#[path = "../tests/common/mod.rs"]
mod common;

use common::{old::*, *};
use smooth::WINDOWS_TO_IOS;

const RUNS: u64 = 40;

type Gesture = (&'static str, bool, fn(&mut Rng) -> Vec<(u64, In)>);

const GESTURES: &[Gesture] = &[
    ("slow, 6 raw per 8 ms", true, |r| swipe(r, 0, 6.0, 1500, 0.0, true, false)),
    ("medium with inertia", true, |r| swipe(r, 0, 40.0, 400, 0.0, true, true)),
    ("fast flick with inertia", true, |r| swipe(r, 0, 150.0, 150, 0.0, true, true)),
    ("vertical, 15% drift", true, |r| swipe(r, 0, 60.0, 400, 0.15, true, true)),
    ("sideways, 15% drift", false, |r| swipe(r, 0, 60.0, 400, 0.15, false, true)),
    ("reversal", true, |r| {
        let mut e = swipe(r, 0, 60.0, 400, 0.0, true, false);
        e.extend(swipe(r, 408_000, -60.0, 400, 0.0, true, false));
        e
    }),
    ("wheel notches, 25/s", true, |r| (0..40).map(|i| (i * 40_000 + r.below(5_000) as u64, In::Wheel(120))).collect()),
    ("medium while typing", true, |r| {
        let mut e = swipe(r, 0, 60.0, 1500, 0.0, true, false);
        e.extend(typing(r, 20, 14.0, 0.0).0);
        e.sort_by_key(|x| x.0);
        e
    }),
];

fn mean(v: &[ScrollStats]) -> ScrollStats {
    let f = |g: fn(&ScrollStats) -> f64| v.iter().map(g).sum::<f64>() / v.len() as f64;
    ScrollStats {
        asked: f(|s| s.asked),
        got: f(|s| s.got),
        leaked: f(|s| s.leaked),
        peak: f(|s| s.peak),
        jump: f(|s| s.jump),
        jerk: f(|s| s.jerk),
        lag50: f(|s| s.lag50),
        lag95: f(|s| s.lag95),
        tail: f(|s| s.tail),
    }
}

fn scroll_table(title: &str, mult: i32, link: impl Fn(&mut Rng) -> Link) {
    println!("\n{title}\n");
    println!("| gesture | path | asked | got | other axis | peak/event | jump | jerk | lag p50 | lag p95 | tail |");
    println!("|---|---|---|---|---|---|---|---|---|---|---|");
    for &(name, vertical, make) in GESTURES {
        let (mut a, mut b) = (Vec::new(), Vec::new());
        for seed in 0..RUNS {
            let mut rng = Rng::new(seed + 1);
            let ev = make(&mut rng);
            let link = link(&mut rng);
            let step = if vertical { 80.0 } else { 200.0 } / mult as f64;
            let slot = link.interval * link.every;
            a.push(scroll_stats(&ev, &play(&ev, &mut Old::new(false, mult), &link, seed), step, vertical, slot));
            b.push(scroll_stats(&ev, &play(&ev, &mut Fixed::with(&[], mult as u8), &link, seed), step, vertical, slot));
        }
        for (who, s) in [("old", mean(&a)), ("new", mean(&b))] {
            println!(
                "| {name} | {who} | {:.1} | {:.1} | {:.1} | {:.1} | {:.2} | {:.2} | {:.0} | {:.0} | {:.0} |",
                s.asked, s.got, s.leaked, s.peak, s.jump, s.jerk, s.lag50, s.lag95, s.tail
            );
        }
    }
}

fn keys_row(name: &str, cps: f64, shortcuts: f64, link: impl Fn(&mut Rng, u64) -> Link) {
    for new in [false, true] {
        let mut delay: Vec<f64> = Vec::new();
        let (mut want_n, mut plain, mut late, mut mixed, mut merged, mut stuck) = (0, 0, 0, 0, 0, 0);
        for seed in 0..RUNS {
            let mut rng = Rng::new(seed + 100);
            let (ev, meant) = typing(&mut rng, 150, cps, shortcuts);
            let want: Vec<Press> = meant.into_iter().map(on_ios).collect();
            let link = link(&mut rng, ev.last().unwrap().0);
            let got = if new { play(&ev, &mut Fixed::with(WINDOWS_TO_IOS, 1), &link, seed) } else { play(&ev, &mut Old::new(true, 1), &link, seed) };
            let s = read_keys(&got);
            want_n += want.len();
            plain += errors(&want, &s.presses);
            late += errors(&want, &s.presses_late);
            mixed += s.mixed;
            merged += s.merged;
            stuck += s.left_down as usize;
            if s.presses.len() == want.len() {
                delay.extend(press_times(&ev).iter().zip(&s.at).map(|(a, b)| (b - a) as f64 / 1e3));
            }
        }
        delay.sort_by(f64::total_cmp);
        let q = |p: f64| delay.get((delay.len() as f64 * p) as usize).copied().unwrap_or(f64::NAN);
        println!("| {name} | {} | {want_n} | {plain} | {late} | {mixed} | {merged} | {stuck}/{RUNS} | {:.0} / {:.0} |", if new { "new" } else { "old" }, q(0.5), q(0.95));
    }
}

fn main() {
    let stalls = |rng: &mut Rng| Link::good().with_stalls(rng, 4_000_000, 2.0);
    scroll_table("Clean 15 ms link, one report on the air at a time, multiplier off", 1, |_| Link::good());
    scroll_table("50-300 ms stalls, multiplier off", 1, stalls);
    scroll_table("50-300 ms stalls, stack buffers 8 reports, multiplier off", 1, |r| Link { stack: 8, ..stalls(r) });
    scroll_table("Untuned link (30 ms, latency 4: a report every 150 ms at worst), multiplier off", 1, |_| Link { interval: 30_000, every: 5, ..Link::good() });
    scroll_table("Clean link, multiplier 8x switched on", 8, |_| Link::good());
    scroll_table("50-300 ms stalls, multiplier 8x switched on", 8, stalls);

    println!("\nKeys, {RUNS} runs of 150 presses\n");
    println!("| case | path | presses | errors | errors if the phone reads the key first | key and modifier in one report | reports with several changes | left down | delay p50 / p95 ms |");
    println!("|---|---|---|---|---|---|---|---|---|");
    keys_row("15/s, rollover, shift, clean", 15.0, 0.0, |_, _| Link::good());
    keys_row("15/s, stalls", 15.0, 0.0, |r, t| Link::good().with_stalls(r, t, 2.0));
    keys_row("10/s, a fifth shortcuts, clean", 10.0, 0.2, |_, _| Link::good());
    keys_row("10/s, a fifth shortcuts, stalls", 10.0, 0.2, |r, t| Link::good().with_stalls(r, t, 2.0));
    keys_row("15/s, 1% of notifies fail", 15.0, 0.0, |_, _| Link { fail: 0.01, ..Link::good() });
    keys_row("20/s, 6 s outage", 20.0, 0.0, |_, _| Link { stalls: vec![(1_000_000, 7_000_000)], ..Link::good() });

    println!("\nWindows drops the keyboard hook once at a random moment, 15/s, 2000 runs\n");
    println!("| raw input fallback | runs with a lost press or wrong case | presses wrong | runs with Shift stuck over 300 ms |");
    println!("|---|---|---|---|");
    for fixed in [false, true] {
        let (mut bad, mut wrong, mut stuck) = (0, 0, 0);
        for seed in 0..2000 {
            let mut rng = Rng::new(seed + 7);
            let (ev, meant) = typing(&mut rng, 60, 15.0, 0.0);
            let gone = rng.range(0.0, ev.last().unwrap().0 as f64) as u64;
            let seen = through_a_lost_hook(&ev, gone, fixed);
            let e = errors(&meant, &presses_of(&seen));
            bad += (e > 0) as u32;
            wrong += e;
            // how long Shift outlives its release
            let ups = |v: &[(u64, In)]| v.iter().filter(|x| x.1 == In::Key(0xE1, false)).map(|x| x.0).collect::<Vec<_>>();
            let (real, got) = (ups(&ev), ups(&seen));
            stuck += real.iter().any(|t| !got.contains(t) && got.iter().find(|g| *g > t).is_none_or(|g| g - t > 300_000)) as u32;
        }
        println!("| {} | {bad} | {wrong} | {stuck} |", if fixed { "without the 100 ms rule" } else { "as shipped" });
    }

    let mut keys = smooth::KeyStream::new(smooth::KeyConfig { shortcuts: WINDOWS_TO_IOS, ..Default::default() });
    let mut scroll = smooth::Scroller::new(smooth::ScrollConfig { gap: 0, ..Default::default() });
    const N: u64 = 2_000_000;
    let t = std::time::Instant::now();
    for i in 0..N {
        let _ = keys.key(4 + (i / 2 % 30) as u8, i % 2 == 0, i);
        std::hint::black_box(keys.next(i));
    }
    let k = t.elapsed();
    let t = std::time::Instant::now();
    for i in 0..N {
        scroll.wheel((i % 50) as i32, i * 8_000);
        std::hint::black_box(scroll.next(i * 8_000));
    }
    println!("\nOne event in and one report out: key {} ns, scroll {} ns", k.as_nanos() as u64 / N, t.elapsed().as_nanos() as u64 / N);
}
